//! WM_PAINT: the background, the lines, the selection in the highlight colors.

use rtl::display::{COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT};
use rtl::gdi::{Rect, ETO_OPAQUE, OPAQUE, TRANSPARENT};
use rtl::user::{WM_CTLCOLOREDIT, WM_CTLCOLORSTATIC, WS_DISABLED};

use super::text::{line_length_in, line_start, with_text};
use super::view::{parent_of, style, Layout, Measure};
use super::{load, State, ES_NOHIDESEL, ES_READONLY};
use crate::{imports, message, window};

/// The edit drawn into its painting's DC (see the module notes).
pub(super) fn draw_edit(window: usize, dc: usize) {
    let Some(s) = load(window) else {
        return;
    };
    let style = style(window);
    let client = window::client_rect(window).unwrap_or_default();
    let quiet = style & (ES_READONLY | WS_DISABLED) != 0;
    let kind = if quiet {
        WM_CTLCOLORSTATIC
    } else {
        WM_CTLCOLOREDIT
    };
    let parent = parent_of(window);
    let mut brush = if parent != 0 {
        message::send(parent, kind, dc as u32, window as i32).unwrap_or(0) as usize
    } else {
        0
    };
    if brush == 0 {
        brush = message::default_procedure(window, kind, dc as u32, window as i32, false) as usize;
    }
    crate::draw::fill(dc, client, brush);
    if style & WS_DISABLED != 0 {
        imports::set_text_color(dc, crate::display::get_sys_color(COLOR_GRAYTEXT as i32));
    }
    let previous = (s.font != 0)
        .then(|| imports::select_object(dc, s.font))
        .flatten();
    imports::set_bk_mode(dc, TRANSPARENT);
    let measure = Measure::lent(window, dc);
    let layout = Layout::of(window, &s, &measure);
    let show_selection = s.sel_min != s.sel_max && (s.focused() || style & ES_NOHIDESEL != 0);
    let _ = with_text(&s, |text| {
        let mut line = s.top_line;
        let mut y = layout.top;
        while line < s.line_count() && y < layout.bottom {
            let start = line_start(&s, line);
            let length = line_length_in(&s, line, text);
            let units = &text[start as usize..(start + length) as usize];
            let x = layout.origin(style, measure.width(&s, units)) - s.scroll_x;
            let selection = if show_selection {
                (
                    s.sel_min.clamp(start, start + length) - start,
                    s.sel_max.clamp(start, start + length) - start,
                )
            } else {
                (0, 0)
            };
            draw_line(dc, &s, &measure, x, y, layout.line, units, selection);
            line += 1;
            y += layout.line;
        }
    });
    drop(measure);
    if let Some(previous) = previous {
        imports::select_object(dc, previous);
    }
}

/// One line's `units` drawn at (`x`, `y`), its part from `selection.0` to `selection.1` in the
/// selection's colors.
#[allow(clippy::too_many_arguments)]
fn draw_line(
    dc: usize,
    s: &State,
    measure: &Measure,
    x: i32,
    y: i32,
    height: i32,
    units: &[u16],
    selection: (u32, u32),
) {
    let (from, to) = (selection.0 as usize, selection.1 as usize);
    let mut pen = x;
    for (part, selected) in [
        (&units[..from], false),
        (&units[from..to], true),
        (&units[to..], false),
    ] {
        if part.is_empty() {
            continue;
        }
        let width = measure.width(s, part);
        if selected {
            let text = imports::text_color(dc);
            imports::set_text_color(
                dc,
                crate::display::get_sys_color(COLOR_HIGHLIGHTTEXT as i32),
            );
            imports::set_bk_color(dc, crate::display::get_sys_color(COLOR_HIGHLIGHT as i32));
            imports::set_bk_mode(dc, OPAQUE);
            let rect = Rect {
                left: pen,
                top: y,
                right: pen + width,
                bottom: y + height,
            };
            draw_units(dc, s, pen, y, ETO_OPAQUE, Some(&rect), part);
            imports::set_bk_mode(dc, TRANSPARENT);
            imports::set_text_color(dc, text);
        } else {
            draw_units(dc, s, pen, y, 0, None, part);
        }
        pen += width;
    }
}

/// `units` drawn at (`x`, `y`), as the edit shows them (its password character for each).
fn draw_units(
    dc: usize,
    s: &State,
    x: i32,
    y: i32,
    options: u32,
    rect: Option<&Rect>,
    units: &[u16],
) {
    if s.mask() == 0 {
        imports::ext_text_out(dc, x, y, options, rect, units);
        return;
    }
    let stars = [s.mask() as u16; 64];
    let one = imports::text_width(dc, &stars[..1]).unwrap_or(0);
    let mut pen = x;
    for chunk in units.chunks(stars.len()) {
        imports::ext_text_out(dc, pen, y, options, rect, &stars[..chunk.len()]);
        pen += one * chunk.len() as i32;
    }
}
