//! The drawing: invalidation, items drawn at once, WM_PAINT.

use rtl::display::{COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT};
use rtl::gdi::{Rect, TRANSPARENT};
use rtl::user::{WM_CTLCOLORLISTBOX, WM_DRAWITEM, WS_DISABLED};

use super::consts::{
    ETO_CLIPPED,
    LBS_USETABSTOPS,
    ODA_DRAWENTIRE,
    ODA_FOCUS,
    ODS_DISABLED,
    ODS_FOCUS,
    ODS_SELECTED,
    ODT_LISTBOX,
    TEXT_INDENT,
};
use super::geometry::{client, item_rect};
use super::items::{item, with_item_text};
use super::owner::{id_of, to_owner, DrawItemStruct};
use super::state::{load, OwnerDraw, State, NO_REDRAW};
use crate::imports;
use crate::{message, paint, window};

/// The whole client area to be repainted.
pub(super) fn invalidate(window: usize) {
    if load(window).is_some_and(|s| s.flags & NO_REDRAW == 0) {
        let _ = imports::invalidate_rect(window, 0, true);
    }
}

/// The client area from the item `index`'s top down to be repainted (all of it above the top, or
/// for LBS_MULTICOLUMN).
pub(super) fn invalidate_from(window: usize, index: u32) {
    let Some(s) = load(window) else {
        return;
    };
    if s.flags & NO_REDRAW != 0 {
        return;
    }
    if index < s.top || s.multicolumn() {
        invalidate(window);
        return;
    }
    let area = client(window);
    let from = Rect::new(0, item_rect(window, &s, index).top, area.right, area.bottom);
    if !from.is_empty() {
        let _ = imports::invalidate_rect(window, &from as *const Rect as usize, true);
    }
}

/// Whether the list box draws at once: shown, its redraw on.
fn draws(window: usize, s: &State) -> bool {
    s.flags & NO_REDRAW == 0 && window::is_window_visible(window) != 0
}

/// The DC readied: the font selected, the owner's WM_CTLCOLORLISTBOX sent (setting the colors).
/// Answers the brush (the default procedure's for none) and the font replaced.
fn ready_dc(window: usize, s: &State, dc: usize) -> (usize, Option<usize>) {
    let previous = (s.font != 0)
        .then(|| imports::select_object(dc, s.font))
        .flatten();
    let mut brush = if s.owner != 0 {
        message::send(s.owner, WM_CTLCOLORLISTBOX, dc as u32, window as i32).unwrap_or(0) as usize
    } else {
        0
    };
    if brush == 0 {
        brush =
            message::default_procedure(window, WM_CTLCOLORLISTBOX, dc as u32, window as i32, false)
                as usize;
    }
    (brush, previous)
}

/// Whether the item `index` is selected.
pub(super) fn is_selected(s: &State, index: u32) -> bool {
    if s.single() {
        s.selection == index as i32
    } else {
        item(s, index).is_some_and(|value| value.selected != 0)
    }
}

/// The item `index` drawn into the readied `dc` over `brush`: an owner-drawn one by the owner
/// (WM_DRAWITEM with `action`), else its text, with the focus rectangle on the focused caret.
fn draw_item(window: usize, s: &State, dc: usize, brush: usize, index: u32, action: u32) {
    let rect = item_rect(window, s, index);
    let selected = is_selected(s, index);
    let disabled = window::style_of(window).unwrap_or(0) & WS_DISABLED != 0;
    let caret = s.focused() && s.caret == index as i32;
    if s.owner_draw() != OwnerDraw::None {
        let mut state = 0;
        if selected {
            state |= ODS_SELECTED;
        }
        if disabled {
            state |= ODS_DISABLED;
        }
        if action == ODA_FOCUS && caret {
            state |= ODS_FOCUS;
        }
        let mut drawn = DrawItemStruct {
            ctl_type: ODT_LISTBOX,
            ctl_id: id_of(window, s),
            item_id: index,
            item_action: action,
            item_state: state,
            hwnd_item: window as u32,
            hdc: dc as u32,
            rc_item: rect,
            item_data: item(s, index).map_or(0, |value| value.data as u32),
        };
        to_owner(window, WM_DRAWITEM, &mut drawn);
        return;
    }
    let Some(value) = item(s, index) else {
        return;
    };
    let text_color = imports::text_color(dc);
    if selected {
        crate::draw::fill(dc, rect, COLOR_HIGHLIGHT as usize + 1);
        imports::set_text_color(
            dc,
            crate::display::get_sys_color(COLOR_HIGHLIGHTTEXT as i32),
        );
    } else {
        crate::draw::fill(dc, rect, brush);
    }
    if disabled {
        imports::set_text_color(dc, crate::display::get_sys_color(COLOR_GRAYTEXT as i32));
    }
    imports::set_bk_mode(dc, TRANSPARENT);
    with_item_text(&value, |units| {
        if s.style & LBS_USETABSTOPS != 0 && units.contains(&0x09) {
            let mut inner = rect;
            inner.left += TEXT_INDENT;
            crate::draw::draw_text_in(
                dc,
                units,
                inner,
                crate::draw::DT_LEFT
                    | crate::draw::DT_SINGLELINE
                    | crate::draw::DT_EXPANDTABS
                    | crate::draw::DT_NOPREFIX,
            );
        } else {
            imports::ext_text_out(
                dc,
                rect.left + TEXT_INDENT,
                rect.top,
                ETO_CLIPPED,
                Some(&rect),
                units,
            );
        }
    });
    imports::set_text_color(dc, text_color);
    if caret {
        crate::draw::focus_rect_in(dc, rect);
    }
}

/// What a step changed: items to draw at once (each with its owner-draw action), or everything.
pub(super) struct Marks {
    items: [(u32, u32); 6],
    len: usize,
    all: bool,
}

impl Marks {
    pub(super) fn new() -> Marks {
        Marks {
            items: [(0, 0); 6],
            len: 0,
            all: false,
        }
    }

    /// The item `index` to draw for `action` (none for a negative index).
    pub(super) fn add(&mut self, index: i32, action: u32) {
        if index < 0 {
            return;
        }
        if self.len == self.items.len() {
            self.all = true;
            return;
        }
        self.items[self.len] = (index as u32, action);
        self.len += 1;
    }
}

/// The marked items drawn at once in the list box's own DC (when shown, its redraw on), or all of
/// it invalidated.
pub(super) fn draw_marks(window: usize, marks: &Marks) {
    if marks.all {
        invalidate(window);
        return;
    }
    if marks.len == 0 {
        return;
    }
    let Some(s) = load(window) else {
        return;
    };
    if !draws(window, &s) {
        return;
    }
    let dc = crate::dc::get_dc(window);
    if dc == 0 {
        return;
    }
    let (brush, previous) = ready_dc(window, &s, dc);
    let area = client(window);
    for &(index, action) in &marks.items[..marks.len] {
        // Each item's state read again: an owner's WM_DRAWITEM may have sent messages back.
        let Some(s) = load(window) else {
            break;
        };
        if index >= s.count || item_rect(window, &s, index).intersect(area).is_empty() {
            continue;
        }
        draw_item(window, &s, dc, brush, index, action);
    }
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
    crate::dc::release_dc(window, dc);
}

/// WM_PAINT: each item in the update region drawn (owner-drawn: ODA_DRAWENTIRE), the rest in the
/// background brush, then an owner-drawn caret's focus (ODA_FOCUS).
pub(super) fn paint(window: usize) {
    let Some(painting) = paint::Painting::begin(window) else {
        return;
    };
    let Some(s) = load(window) else {
        return;
    };
    if s.flags & NO_REDRAW != 0 {
        return;
    }
    let dc = painting.dc();
    let update = painting.area();
    let area = client(window);
    let (brush, previous) = ready_dc(window, &s, dc);
    if s.multicolumn() {
        crate::draw::fill(dc, update, brush);
    }
    let mut bottom = 0;
    let mut index = s.top;
    // Each item's state read again: an owner's WM_DRAWITEM may have sent messages back.
    while let Some(s) = load(window) {
        if index >= s.count {
            break;
        }
        let rect = item_rect(window, &s, index);
        if (s.multicolumn() && rect.left >= area.right)
            || (!s.multicolumn() && rect.top >= area.bottom)
        {
            break;
        }
        bottom = bottom.max(rect.bottom);
        if !rect.intersect(update).is_empty() {
            draw_item(window, &s, dc, brush, index, ODA_DRAWENTIRE);
        }
        index += 1;
    }
    if !s.multicolumn() && bottom < area.bottom {
        crate::draw::fill(dc, Rect::new(0, bottom, area.right, area.bottom), brush);
    }
    if let Some(s) = load(window) {
        if s.owner_draw() != OwnerDraw::None && s.focused() && (s.caret as u32) < s.count {
            draw_item(window, &s, dc, brush, s.caret as u32, ODA_FOCUS);
        }
    }
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
}
