//! The geometry, the top index and the scroll bars.

use rtl::gdi::Rect;
use rtl::scroll::{
    ScrollInfo,
    SB_HORZ,
    SB_VERT,
    SCROLLINFO_SIZE,
    SIF_DISABLENOSCROLL,
    SIF_PAGE,
    SIF_POS,
    SIF_RANGE,
};
use rtl::user::{WS_HSCROLL, WS_VSCROLL};

use super::consts::LBS_DISABLENOSCROLL;
use super::draw::invalidate;
use super::items::item;
use super::state::{load, store, OwnerDraw, State, NO_REDRAW};
use crate::imports;
use crate::window;

/// The list box's client area (its origin (0, 0)).
pub(super) fn client(window: usize) -> Rect {
    window::client_rect(window).unwrap_or_default()
}

/// The height of a line of `font` (0: the System font), as the list box's DC measures it.
pub(super) fn font_height(window: usize, font: usize) -> u32 {
    let dc = crate::dc::get_dc(window);
    if dc == 0 {
        return 16;
    }
    let previous = (font != 0)
        .then(|| imports::select_object(dc, font))
        .flatten();
    let height = imports::text_metrics(dc).map_or(16, |metric| metric.height.max(1) as u32);
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
    crate::dc::release_dc(window, dc);
    height
}

/// The height of the item `index`.
fn height_of(s: &State, index: u32) -> i32 {
    match s.owner_draw() {
        OwnerDraw::Variable => item(s, index).map_or(s.height(), |value| value.height as i32),
        _ => s.height(),
    }
}

/// The items an LBS_MULTICOLUMN list box's column holds (one at least).
pub(super) fn per_column(window: usize, s: &State) -> u32 {
    (client(window).bottom / s.height()).max(1) as u32
}

/// The item `index`'s rectangle in the client area (above or past it for an item not shown).
pub(super) fn item_rect(window: usize, s: &State, index: u32) -> Rect {
    let area = client(window);
    if s.multicolumn() {
        let rows = per_column(window, s) as i64;
        let offset = i64::from(index) - i64::from(s.top);
        let column = offset.div_euclid(rows) as i32;
        let row = offset.rem_euclid(rows) as i32;
        let left = column * s.column();
        let top = row * s.height();
        return Rect::new(left, top, left + s.column(), top + s.height());
    }
    let top = match s.owner_draw() {
        OwnerDraw::Variable => {
            let (from, to, sign) = if index >= s.top {
                (s.top, index, 1)
            } else {
                (index, s.top, -1)
            };
            sign * (from..to).map(|at| height_of(s, at)).sum::<i32>()
        }
        _ => (i64::from(index) - i64::from(s.top)) as i32 * s.height(),
    };
    Rect::new(0, top, area.right, top + height_of(s, index))
}

/// How many items show whole from the top (one at least): a page.
pub(super) fn page(window: usize, s: &State) -> u32 {
    let area = client(window);
    if s.multicolumn() {
        let columns = (area.right / s.column()).max(1) as u32;
        return per_column(window, s) * columns;
    }
    match s.owner_draw() {
        OwnerDraw::Variable => {
            let mut bottom = 0;
            let mut shown = 0;
            for index in s.top..s.count {
                bottom += height_of(s, index);
                if bottom > area.bottom {
                    break;
                }
                shown += 1;
            }
            shown.max(1)
        }
        _ => (area.bottom / s.height()).max(1) as u32,
    }
}

/// The highest top index: the one that shows the last items at the bottom.
pub(super) fn most_top(window: usize, s: &State) -> u32 {
    let area = client(window);
    if s.multicolumn() {
        let rows = per_column(window, s);
        let columns = (area.right / s.column()).max(1) as u32;
        let last_column = s.count.saturating_sub(1) / rows;
        return last_column.saturating_sub(columns - 1) * rows;
    }
    match s.owner_draw() {
        OwnerDraw::Variable => {
            let mut room = area.bottom;
            let mut top = s.count;
            while top > 0 {
                room -= height_of(s, top - 1);
                if room < 0 {
                    break;
                }
                top -= 1;
            }
            top.min(s.count.saturating_sub(1))
        }
        _ => s
            .count
            .saturating_sub((area.bottom / s.height()).max(1) as u32),
    }
}

/// The item under the client point (`x`, `y`), or the nearest one and true when the point is past
/// the items (outside the client area, or below the last item).
pub(super) fn item_at(window: usize, s: &State, x: i32, y: i32) -> (u32, bool) {
    if s.count == 0 {
        return (0, true);
    }
    let area = client(window);
    let outside = !area.contains(x, y);
    let (x, y) = (
        x.clamp(0, (area.right - 1).max(0)),
        y.clamp(0, (area.bottom - 1).max(0)),
    );
    let found = if s.multicolumn() {
        let rows = per_column(window, s);
        let row = (y / s.height()).min(rows as i32 - 1) as u32;
        s.top + (x / s.column()) as u32 * rows + row
    } else {
        match s.owner_draw() {
            OwnerDraw::Variable => {
                let mut bottom = 0;
                let mut at = s.top;
                while at < s.count {
                    bottom += height_of(s, at);
                    if y < bottom {
                        break;
                    }
                    at += 1;
                }
                at
            }
            _ => s.top + (y / s.height()) as u32,
        }
    };
    if found >= s.count {
        (s.count - 1, true)
    } else {
        (found, outside)
    }
}

/// The list box's own scroll bar set: WS_VSCROLL's to the items and the top index, an
/// LBS_MULTICOLUMN one's WS_HSCROLL to its columns (hidden when all show, disabled with
/// LBS_DISABLENOSCROLL).
pub(super) fn update_scroll(window: usize) {
    let Some(s) = load(window) else {
        return;
    };
    if s.flags & NO_REDRAW != 0 {
        return;
    }
    let (bar, wanted, max, page, pos) = if s.multicolumn() {
        let rows = per_column(window, &s);
        let columns = (client(window).right / s.column()).max(1) as u32;
        (
            SB_HORZ,
            WS_HSCROLL,
            s.count.saturating_sub(1) / rows,
            columns,
            s.top / rows,
        )
    } else {
        (
            SB_VERT,
            WS_VSCROLL,
            s.count.saturating_sub(1),
            page(window, &s),
            s.top,
        )
    };
    // The bar the creation's style asked for: SetScrollInfo hiding it clears the style's bit.
    if s.style & wanted == 0 {
        return;
    }
    let info = ScrollInfo {
        cb_size: SCROLLINFO_SIZE,
        mask: SIF_RANGE
            | SIF_PAGE
            | SIF_POS
            | if s.style & LBS_DISABLENOSCROLL != 0 {
                SIF_DISABLENOSCROLL
            } else {
                0
            },
        min: 0,
        max: max as i32,
        page: if s.count == 0 { 1 } else { page },
        pos: pos as i32,
        track_pos: 0,
    };
    // SAFETY: the local structure, whole.
    unsafe { crate::scrollbar::set_scroll_info(window, bar, &raw const info, 1) };
}

/// The top index set to `top` (kept to the items; a column's first for LBS_MULTICOLUMN), the list
/// box redrawn and its scroll bar set when it moved.
pub(super) fn set_top(window: usize, top: u32) {
    let Some(mut s) = load(window) else {
        return;
    };
    let mut top = top.min(most_top(window, &s));
    if s.multicolumn() {
        let rows = per_column(window, &s);
        top -= top % rows;
    }
    if top == s.top {
        return;
    }
    s.top = top;
    store(window, &s);
    invalidate(window);
    update_scroll(window);
}

/// The list box scrolled to show the item `index` whole.
pub(super) fn show_item(window: usize, index: u32) {
    let Some(s) = load(window) else {
        return;
    };
    if index >= s.count {
        return;
    }
    if index < s.top {
        set_top(window, index);
        return;
    }
    if s.multicolumn() {
        let shown = page(window, &s);
        if index >= s.top + shown {
            let rows = per_column(window, &s);
            set_top(window, (index / rows + 1) * rows - shown);
        }
        return;
    }
    let area = client(window);
    let mut top = s.top;
    let mut probe = s;
    loop {
        probe.top = top;
        if item_rect(window, &probe, index).bottom <= area.bottom || top >= index {
            break;
        }
        top += 1;
    }
    if top != s.top {
        set_top(window, top);
    }
}
