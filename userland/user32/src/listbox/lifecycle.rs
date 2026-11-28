//! Creation, size, font and destruction.

use rtl::user::{WS_BORDER, WS_EX_CLIENTEDGE};
use rtl::window::{
    GWL_EXSTYLE,
    GWL_STYLE,
    SWP_FRAMECHANGED,
    SWP_NOACTIVATE,
    SWP_NOMOVE,
    SWP_NOSIZE,
    SWP_NOZORDER,
};

use super::consts::{LBS_COMBOBOX, LBS_NOINTEGRALHEIGHT, LBS_NOREDRAW};
use super::content::remove_all;
use super::geometry::{font_height, update_scroll};
use super::owner::measure;
use super::state::{kept, load, store, OwnerDraw, State, NO_REDRAW, SIZING};
use crate::imports::{self, LMEM_FIXED, LMEM_ZEROINIT};
use crate::window;

/// WM_NCCREATE: the state made, WS_BORDER turned into WS_EX_CLIENTEDGE (a combo box's list keeps
/// it, its owner the combo box lpCreateParams names); false for no room.
pub(super) fn create(window: usize, lparam: i32) -> bool {
    let Ok(data) = window::window_data(window) else {
        return false;
    };
    let Some(block) =
        imports::local_alloc(LMEM_FIXED | LMEM_ZEROINIT, core::mem::size_of::<State>())
    else {
        return false;
    };
    if !kept::keep(window, block) {
        imports::local_free(block);
        return false;
    }
    let combo = data.style & LBS_COMBOBOX != 0;
    let mut owner = data.parent as usize;
    if combo && lparam != 0 {
        // SAFETY: WM_NCCREATE's lParam as the window manager hands it over: a CREATESTRUCT (its
        // first field lpCreateParams in either form).
        let params =
            unsafe { rtl::edge::In::new(lparam as u32 as usize as *const u32) }.read() as usize;
        if crate::combobox::is_combo_box(params) {
            owner = params;
        }
    }
    let s = State {
        owner,
        selection: -1,
        anchor: -1,
        item_height: 16,
        flags: if data.style & LBS_NOREDRAW != 0 {
            NO_REDRAW
        } else {
            0
        },
        id: data.id,
        locale: imports::thread_locale(),
        style: data.style,
        ..State::default()
    };
    store(window, &s);
    if data.style & WS_BORDER != 0 && !combo {
        let _ = imports::set_window_long(window, GWL_STYLE, data.style & !WS_BORDER, false);
        let _ =
            imports::set_window_long(window, GWL_EXSTYLE, data.ex_style | WS_EX_CLIENTEDGE, false);
        window::set_window_pos(
            window,
            0,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
    true
}

/// WM_CREATE: the item height from the font (LBS_OWNERDRAWFIXED: from WM_MEASUREITEM), the column
/// width set, the list box cut to whole items, its scroll bar set.
pub(super) fn created(window: usize) {
    let Some(mut s) = load(window) else {
        return;
    };
    s.item_height = font_height(window, s.font);
    s.column_width = 15 * average_width(window, s.font).max(1);
    store(window, &s);
    if s.owner_draw() == OwnerDraw::Fixed {
        let height = measure(window, 0, 0);
        if let Some(mut s) = load(window) {
            s.item_height = height.max(1);
            store(window, &s);
        }
    }
    fit_whole_items(window);
    update_scroll(window);
}

/// The average character width of `font` (0: the System font).
pub(super) fn average_width(window: usize, font: usize) -> u32 {
    let dc = crate::dc::get_dc(window);
    if dc == 0 {
        return 8;
    }
    let previous = (font != 0)
        .then(|| imports::select_object(dc, font))
        .flatten();
    let width = imports::text_metrics(dc).map_or(8, |metric| metric.ave_char_width.max(1) as u32);
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
    crate::dc::release_dc(window, dc);
    width
}

/// Without LBS_NOINTEGRALHEIGHT, a list box of one item height cut to show whole items (its client
/// height a multiple of it), as Windows 2000's sizes itself.
pub(super) fn fit_whole_items(window: usize) {
    let Some(mut s) = load(window) else {
        return;
    };
    if s.style & LBS_NOINTEGRALHEIGHT != 0
        || s.owner_draw() == OwnerDraw::Variable
        || s.flags & SIZING != 0
    {
        return;
    }
    let Ok(info) = window::window_info(window) else {
        return;
    };
    let height = info.client.bottom - info.client.top;
    let extra = height % s.height();
    if extra == 0 || height <= s.height() {
        return;
    }
    s.flags |= SIZING;
    store(window, &s);
    let width = info.window.right - info.window.left;
    let whole = info.window.bottom - info.window.top - extra;
    window::set_window_pos(
        window,
        0,
        0,
        0,
        width,
        whole,
        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    if let Some(mut s) = load(window) {
        s.flags &= !SIZING;
        store(window, &s);
    }
}

/// WM_NCDESTROY: the items removed (owner-drawn: WM_DELETEITEMs), the record dropped, the state
/// freed.
pub(super) fn destroy(window: usize) {
    remove_all(window);
    let Some(s) = load(window) else {
        return;
    };
    let Some(block) = kept::forget(window) else {
        return;
    };
    if s.items != 0 {
        imports::local_free(s.items);
    }
    imports::local_free(block);
}
