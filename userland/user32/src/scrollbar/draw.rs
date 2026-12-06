//! The scroll bars' drawing: a bar's arrows, track and thumb into a DC, a window's own bars in
//! its non-client area, and a combo box's scroll button.

use rtl::display::{COLOR_3DFACE, COLOR_3DHILIGHT, COLOR_3DSHADOW, COLOR_BTNTEXT, COLOR_SCROLLBAR};
use rtl::gdi::Rect;
use rtl::nonclient::Frame;
use rtl::scroll::*;
use rtl::user::WS_DISABLED;

use super::window_bars;
use crate::draw::{self, BF_MIDDLE, BF_RECT, EDGE_RAISED};
use crate::{imports, window};

// --- Drawing -------------------------------------------------------------------------------------

/// A system color's brush (its index plus one).
fn color(index: u32) -> usize {
    index as usize + 1
}

/// The bar of parameters `data` drawn into `dc` at `rect`, `vertical` or not, its arrows
/// `disabled` (ESB_DISABLE_LTUP, ESB_DISABLE_RTDN) or the whole bar `inactive`: an arrow button
/// at each end, the track between them and the thumb on it ([`Layout`]).
pub fn draw_bar(
    dc: usize,
    rect: Rect,
    vertical: bool,
    data: &ScrollData,
    disabled: u32,
    inactive: bool,
) {
    let disabled = if inactive { ESB_DISABLE_BOTH } else { disabled };
    let layout = Layout::of(rect, vertical, data, disabled != ESB_DISABLE_BOTH);
    draw::fill(dc, layout.track, color(COLOR_SCROLLBAR));
    let (start, end) = if vertical {
        (Arrow::Up, Arrow::Down)
    } else {
        (Arrow::Left, Arrow::Right)
    };
    draw_arrow(dc, layout.start, start, disabled & ESB_DISABLE_LTUP != 0);
    draw_arrow(dc, layout.end, end, disabled & ESB_DISABLE_RTDN != 0);
    if let Some(thumb) = layout.thumb {
        draw::draw_edge_in(dc, thumb, EDGE_RAISED, BF_RECT | BF_MIDDLE);
    }
}

/// Which way an arrow points.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Arrow {
    Up,
    Down,
    Left,
    Right,
}

/// An arrow button: a raised face with the arrow's triangle in its middle, grayed (embossed) when
/// `disabled`.
fn draw_arrow(dc: usize, rect: Rect, arrow: Arrow, disabled: bool) {
    if rect.is_empty() {
        return;
    }
    let (inner, _) = draw::draw_edge_in(dc, rect, EDGE_RAISED, BF_RECT | BF_MIDDLE);
    draw_glyph(dc, inner, arrow, disabled);
}

/// A combo box's button (DrawFrameControl's DFCS_SCROLLCOMBOBOX): a down arrow's button, pushed
/// (a flat edge in COLOR_3DSHADOW, the arrow a pixel down and to the right) or not, its arrow
/// grayed when `disabled`.
pub fn draw_combo_button(dc: usize, rect: Rect, pushed: bool, disabled: bool) {
    if rect.is_empty() {
        return;
    }
    if !pushed {
        draw_arrow(dc, rect, Arrow::Down, disabled);
        return;
    }
    draw::frame_in(dc, rect, color(COLOR_3DSHADOW));
    let inner = rect.inflate(-1, -1);
    draw::fill(dc, inner, color(COLOR_3DFACE));
    draw_glyph(
        dc,
        inner.inflate(-1, -1).offset(1, 1),
        Arrow::Down,
        disabled,
    );
}

/// An arrow's triangle in the middle of a button's face `inner`, grayed (embossed) when `disabled`.
fn draw_glyph(dc: usize, inner: Rect, arrow: Arrow, disabled: bool) {
    // A triangle of `size` rows, the widest 2 * size - 1 pixels, centred in the face.
    let size = (inner.width().min(inner.height()) / 3).max(1);
    let cx = inner.left + inner.width() / 2;
    let cy = inner.top + inner.height() / 2;
    let triangle = |dc: usize, dx: i32, dy: i32, brush: usize| {
        let lead = size / 2;
        for row in 0..size {
            // The row's distance from the point, and the row's half-width.
            let (along, half) = (row - lead, row);
            let rect = match arrow {
                Arrow::Up => Rect::new(cx - half, cy + along, cx + half + 1, cy + along + 1),
                Arrow::Down => Rect::new(cx - half, cy - along, cx + half + 1, cy - along + 1),
                Arrow::Left => Rect::new(cx + along, cy - half, cx + along + 1, cy + half + 1),
                Arrow::Right => Rect::new(cx - along, cy - half, cx - along + 1, cy + half + 1),
            };
            draw::fill(dc, rect.offset(dx, dy), brush);
        }
    };
    if disabled {
        triangle(dc, 1, 1, color(COLOR_3DHILIGHT));
        triangle(dc, 0, 0, color(COLOR_3DSHADOW));
    } else {
        triangle(dc, 0, 0, color(COLOR_BTNTEXT));
    }
}

/// A window's own bars drawn in its non-client area, as its styles show them, with the square
/// between two bars in the face color, when the window is visible; nothing for a window with no
/// bars shown.
pub fn draw_window_bars(window: usize) {
    if window::is_window_visible(window) == 0 {
        return;
    }
    let Some(framed) = crate::nonclient::Framed::of(window) else {
        return;
    };
    let frame = framed.frame();
    let local = framed.local();
    let (vertical, horizontal) = frame.scroll_bars(local);
    if vertical.is_none() && horizontal.is_none() {
        return;
    }
    let Ok(dc) = imports::get_window_dc(window) else {
        return;
    };
    let dc = dc as usize;
    draw_frame_bars(dc, window, &frame, local);
    let _ = imports::delete_dc(dc);
}

/// The bars of `frame` (a window's, at `local`) drawn into `dc`, a DC of the whole window.
pub fn draw_frame_bars(dc: usize, window: usize, frame: &Frame, local: Rect) {
    let (vertical, horizontal) = frame.scroll_bars(local);
    let bars = window_bars(window).unwrap_or(ScrollBars::WINDOW);
    let inactive = window::style_of(window).unwrap_or(0) & WS_DISABLED != 0;
    if let Some(rect) = vertical {
        draw_bar(dc, rect, true, &bars.vert, bars.disabled(SB_VERT), inactive);
    }
    if let Some(rect) = horizontal {
        draw_bar(
            dc,
            rect,
            false,
            &bars.horz,
            bars.disabled(SB_HORZ),
            inactive,
        );
    }
    if let (Some(vertical), Some(horizontal)) = (vertical, horizontal) {
        let corner = Rect::new(
            vertical.left,
            horizontal.top,
            vertical.right,
            horizontal.bottom,
        );
        draw::fill(dc, corner, color(COLOR_3DFACE));
    }
}
