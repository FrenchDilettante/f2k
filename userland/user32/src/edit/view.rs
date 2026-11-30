//! Measuring the text in the edit's font, the formatting rectangle, the caret's place and the
//! scrolling that follows it, and the notifications to the parent.

use rtl::user::{WM_COMMAND, WS_CHILD};

use super::text::{line_length_in, line_of, line_start, with_text};
use super::{load, store, State, ES_ALIGN, ES_CENTER, ES_RIGHT, MARGIN};
use crate::{caret, imports, message, window};

// --- Measuring -----------------------------------------------------------------------------------

/// A DC of the edit's client area in its font, to measure the text with; released when dropped
/// (a painting's DC, lent, is not).
pub(super) struct Measure {
    window: usize,
    dc: usize,
    previous: Option<usize>,
    owned: bool,
}

impl Measure {
    /// A DC of `window` in `font` (0: the DC's own); none when the window has none.
    pub(super) fn new(window: usize, font: usize) -> Option<Measure> {
        let dc = crate::dc::get_dc(window);
        if dc == 0 {
            return None;
        }
        let previous = (font != 0)
            .then(|| imports::select_object(dc, font))
            .flatten();
        Some(Measure {
            window,
            dc,
            previous,
            owned: true,
        })
    }

    /// The painting's DC `dc`, its font already selected.
    pub(super) fn lent(window: usize, dc: usize) -> Measure {
        Measure {
            window,
            dc,
            previous: None,
            owned: false,
        }
    }

    /// The width of `units` as the edit shows them (its password character for each, when it has
    /// one).
    pub(super) fn width(&self, s: &State, units: &[u16]) -> i32 {
        if units.is_empty() {
            return 0;
        }
        if s.mask() != 0 {
            let one = imports::text_width(self.dc, &[s.mask() as u16]).unwrap_or(0);
            return one * units.len() as i32;
        }
        imports::text_width(self.dc, units).unwrap_or(0)
    }

    /// A line's height: the font's.
    pub(super) fn line_height(&self) -> i32 {
        imports::text_metrics(self.dc).map_or(16, |metric| metric.height.max(1))
    }
}

impl Drop for Measure {
    fn drop(&mut self) {
        if let Some(previous) = self.previous {
            imports::select_object(self.dc, previous);
        }
        if self.owned {
            crate::dc::release_dc(self.window, self.dc);
        }
    }
}

/// The rectangle the text is formatted in (client coordinates), and a line's height.
#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) right: i32,
    pub(super) bottom: i32,
    pub(super) line: i32,
}

impl Layout {
    /// The layout of the edit `window` whose state is `s` (its margins inside the rectangle's).
    pub(super) fn of(window: usize, s: &State, measure: &Measure) -> Layout {
        let client = window::client_rect(window).unwrap_or_default();
        let left = client.left + MARGIN + s.left_margin as i32;
        Layout {
            left,
            top: client.top + MARGIN,
            right: (client.right - MARGIN - s.right_margin as i32).max(left),
            bottom: client.bottom,
            line: measure.line_height(),
        }
    }

    pub(super) fn width(&self) -> i32 {
        self.right - self.left
    }

    /// The lines it shows whole (one at least).
    pub(super) fn visible_lines(&self) -> u32 {
        ((self.bottom - self.top) / self.line).max(1) as u32
    }

    /// Where a line `width` wide starts, as the style aligns it (a line wider than the rectangle
    /// starts at its left, and scrolls).
    pub(super) fn origin(&self, style: u32, width: i32) -> i32 {
        if width >= self.width() {
            return self.left;
        }
        match style & ES_ALIGN {
            ES_RIGHT => self.right - width,
            ES_CENTER => self.left + (self.width() - width) / 2,
            _ => self.left,
        }
    }
}

/// The point (client coordinates) of the unit `at`, the edit's scrolling brought to show it when
/// `scroll`, and the line it is on: `text` is the edit's text.
pub(super) fn point_of(
    s: &mut State,
    style: u32,
    measure: &Measure,
    layout: &Layout,
    text: &[u16],
    at: u32,
    scroll: bool,
) -> (i32, i32) {
    let line = line_of(s, at);
    let start = line_start(s, line) as usize;
    let end = (start + line_length_in(s, line, text) as usize).min(text.len());
    let units = &text[start..end];
    let width = measure.width(s, units);
    let before = measure.width(s, &units[..(at as usize - start).min(units.len())]);
    let origin = layout.origin(style, width);
    if scroll {
        let x = origin + before;
        let view = layout.width();
        if !s.multiline() && width < view {
            s.scroll_x = 0;
        } else if x - s.scroll_x >= layout.right {
            s.scroll_x = x - layout.left - view * 2 / 3;
        } else if x - s.scroll_x < layout.left {
            s.scroll_x = (x - layout.left - view / 3).max(0);
        }
        s.scroll_x = s.scroll_x.max(0);
        if s.multiline() {
            let shown = layout.visible_lines();
            if line < s.top_line {
                s.top_line = line;
            } else if line >= s.top_line + shown {
                s.top_line = line + 1 - shown;
            }
        }
    }
    (
        origin + before - s.scroll_x,
        layout.top + (line as i32 - s.top_line as i32) * layout.line,
    )
}

// --- The view ------------------------------------------------------------------------------------

pub(super) fn style(window: usize) -> u32 {
    window::style_of(window).unwrap_or(0)
}

pub(super) fn invalidate(window: usize) {
    let _ = imports::invalidate_rect(window, 0, false);
}

/// The caret moved to the selection's caret end, the edit scrolled to show it when `follow` (the
/// text read when it has any, as Windows 2000's caret placement reads it: the capture's err=0).
pub(super) fn place_caret(window: usize, s: &mut State, follow: bool) {
    let Some(measure) = Measure::new(window, s.font) else {
        return;
    };
    let layout = Layout::of(window, s, &measure);
    let style = style(window);
    let at = s.caret;
    let point = if s.length == 0 && follow {
        let origin = layout.origin(style, 0);
        s.scroll_x = 0;
        s.top_line = 0;
        (origin, layout.top)
    } else {
        let mut state = *s;
        let point = with_text(s, |text| {
            point_of(&mut state, style, &measure, &layout, text, at, follow)
        });
        s.scroll_x = state.scroll_x;
        s.top_line = state.top_line;
        point.unwrap_or((layout.left, layout.top))
    };
    caret::set_caret_pos(point.0, point.1);
}

/// The view brought to the state: the caret hidden, placed (when the edit has the focus), the
/// control redrawn, the caret shown (see the module notes on an edit without the focus).
pub(super) fn update_view(window: usize) {
    refresh(window, true);
}

/// [`update_view`], the edit scrolled to show the caret when `follow`.
fn refresh(window: usize, follow: bool) {
    caret::show_or_hide(window, false);
    if let Some(mut s) = load(window) {
        if s.focused() {
            place_caret(window, &mut s, follow);
            store(window, &s);
        }
    }
    invalidate(window);
    caret::show_or_hide(window, true);
}

/// The lines the edit shows whole; none when it has no DC to measure them with.
pub(super) fn visible_lines(window: usize, s: &State) -> Option<u32> {
    let measure = Measure::new(window, s.font)?;
    Some(Layout::of(window, s, &measure).visible_lines())
}

/// A multiline edit's lines scrolled by `lines` (EM_LINESCROLL, EM_SCROLL), its first line shown
/// kept from 0 to the one that shows the last line at the bottom; the lines it moved.
pub(super) fn scroll_lines(window: usize, s: &mut State, lines: i32) -> i32 {
    let Some(shown) = visible_lines(window, s) else {
        return 0;
    };
    let most = i64::from(s.line_count().saturating_sub(shown));
    let top = (i64::from(s.top_line) + i64::from(lines)).clamp(0, most);
    let moved = (top - i64::from(s.top_line)) as i32;
    if moved != 0 {
        s.top_line = top as u32;
        store(window, s);
        refresh(window, false);
    }
    moved
}

/// The edit's parent: the window its notifications go to (0 for none).
pub(super) fn parent_of(window: usize) -> usize {
    if style(window) & WS_CHILD == 0 {
        return 0;
    }
    window::links(window).map_or(0, |links| links.parent as usize)
}

/// The notification `code` sent to the edit's parent (WM_COMMAND: its id and the code, the edit's
/// handle).
pub(super) fn notify(window: usize, code: u32) {
    let parent = parent_of(window);
    if parent == 0 {
        return;
    }
    let id = window::window_data(window).map_or(0, |data| data.id);
    let _ = message::send(
        parent,
        WM_COMMAND,
        code << 16 | (id & 0xFFFF),
        window as i32,
    );
}
