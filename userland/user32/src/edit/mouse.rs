//! The mouse, as Windows 2000's edit takes it (SLMouseMotion and MLMouseMotion):
//!
//! - WM_LBUTTONDOWN on an edit without the focus collapses its selection at the caret (not with
//!   ES_NOHIDESEL) and takes the focus; when the focus does not come (its parent kept it), the
//!   press does nothing more, and a combo box's edit (ES_COMBOBOX) stops there too. Otherwise the
//!   caret goes to the boundary nearest the point, the selection collapsed there, or reaching from
//!   its anchor (the end the caret is not at) with MK_SHIFT, and the edit takes the capture;
//! - WM_MOUSEMOVE while the button is down moves the caret to the point, the selection reaching
//!   from the anchor; past the formatting rectangle (sideways for a single-line edit, above or
//!   below for a multiline one) a timer replays the last point, faster the farther it is, so the
//!   text scrolls by itself (Windows 2000's IDSYS_SCROLL system timer: F2K has no system timers, so
//!   it is a timer of the edit's with the same id);
//! - WM_LBUTTONDBLCLK selects the word at the caret with the blanks after it (the default word
//!   break: a word is a run of anything but spaces and tabs; punctuation is part of it; a line
//!   break ends it) and takes the capture: a drag then extends by words from it;
//! - WM_LBUTTONUP, or the capture going elsewhere (WM_CAPTURECHANGED), ends the press;
//! - WM_MOUSEWHEEL turns a multiline edit's lines (not with Shift or Ctrl, which go to the default
//!   procedure, as a single-line edit's wheel does): a notch (WHEEL_DELTA) scrolls
//!   SPI_GETWHEELSCROLLLINES' lines, 3 (F2K keeps no setting: Windows 2000's default), at most the
//!   lines shown less one; a turn less than a notch is kept for the next.
//!
//! The hit test is SLMouseToIch's and MLMouseToIch's, which EM_CHARFROMPOS answers too: in a
//! single-line edit a point left of the formatting rectangle is the character before the first one
//! shown, right of it the one after the last shown (so a drag outside scrolls one step at a time),
//! a password's point the character it falls on; otherwise the nearest boundary (a tie to the
//! left). In a multiline edit the line is the one under the point, the one above the first shown
//! when above the rectangle, the one after the last shown when below its whole lines; along the
//! line the nearest boundary, the line's end past it.

use rtl::user::{MK_CONTROL, MK_SHIFT};

use super::keys::reach;
use super::text::{line_length_in, line_of, line_start, with_text};
use super::view::{scroll_lines, style, update_view, visible_lines, Layout, Measure};
use super::{load, store, State, ES_NOHIDESEL, MOUSE_DOWN, SCROLLING, SPACE, TAB, WORDS};
use crate::combobox::ES_COMBOBOX;
use crate::imports;

/// The auto-scroll timer's id: Windows 2000's IDSYS_SCROLL.
pub(super) const SCROLL_TIMER: u32 = 0xFFFE;

/// The auto-scroll timer's period at the rectangle's edge, and what each pixel farther takes off it
/// (Windows 2000's dtScroll - 16 x the distance), down to the least F2K's timers keep.
const SCROLL_PERIOD: u32 = 100;
const SCROLL_PER_PIXEL: u32 = 16;
const SCROLL_LEAST: u32 = 10;

/// A notch of the wheel, and the lines it scrolls (SPI_GETWHEELSCROLLLINES' default).
const WHEEL_DELTA: i32 = 120;
const WHEEL_SCROLL_LINES: u32 = 3;

/// A mouse message's lParam as its client point.
fn point(lparam: u32) -> (i32, i32) {
    (
        i32::from(lparam as u16 as i16),
        i32::from((lparam >> 16) as u16 as i16),
    )
}

// --- The hit test --------------------------------------------------------------------------------

/// The boundary of `units`, a line drawn from `origin`, nearest `x` (a tie to the left); `width`
/// measures a run of units as the edit shows them.
fn nearest(units: &[u16], origin: i32, x: i32, width: &impl Fn(&[u16]) -> i32) -> u32 {
    let mut at = origin;
    for i in 0..units.len() {
        let next = at + width(&units[i..i + 1]);
        if x < next {
            return if x - at > next - x { i + 1 } else { i } as u32;
        }
        at = next;
    }
    units.len() as u32
}

/// A single-line edit's unit at `x`, its line `units` drawn from `origin` in the rectangle from
/// `left` to `right`; `mask` the width of its password character (0: none). See the module notes.
fn single_hit(
    units: &[u16],
    origin: i32,
    (left, right): (i32, i32),
    x: i32,
    mask: i32,
    width: &impl Fn(&[u16]) -> i32,
) -> u32 {
    let length = units.len() as u32;
    let boundaries = || (0..=units.len()).map(move |i| (i as u32, origin + width(&units[..i])));
    if x <= left {
        let first = boundaries()
            .find(|&(_, at)| at >= left)
            .map_or(length, |(i, _)| i);
        return first.saturating_sub(1);
    }
    if x > right {
        let last = boundaries()
            .take_while(|&(_, at)| at <= right)
            .last()
            .map_or(0, |(i, _)| i);
        return (last + 1).min(length);
    }
    if mask > 0 {
        return (((x - origin) / mask).max(0) as u32).min(length);
    }
    nearest(units, origin, x, width)
}

/// A multiline edit's line at `y`: `top` the first line shown, `count` the lines, `shown` the
/// whole lines shown from `rect_top`, each `height` high. See the module notes.
fn line_at(top: u32, count: u32, shown: u32, rect_top: i32, height: i32, y: i32) -> u32 {
    let last = count.saturating_sub(1);
    if y < rect_top {
        return top.saturating_sub(1).min(last);
    }
    let row = ((y - rect_top) / height.max(1)) as u32;
    if row >= shown {
        return (top + shown).min(last);
    }
    (top + row).min(last)
}

/// The unit the client point (`x`, `y`) falls on in the edit `window`, and its line (see the
/// module notes); the caret's when the edit has no DC to measure with.
pub(super) fn unit_at(window: usize, s: &State, x: i32, y: i32) -> (u32, u32) {
    let fallback = (s.caret, line_of(s, s.caret));
    let Some(measure) = Measure::new(window, s.font) else {
        return fallback;
    };
    let layout = Layout::of(window, s, &measure);
    let style = style(window);
    let line = if s.multiline() {
        line_at(
            s.top_line,
            s.line_count(),
            layout.visible_lines(),
            layout.top,
            layout.line,
            y,
        )
    } else {
        0
    };
    with_text(s, |text| {
        let start = line_start(s, line) as usize;
        let end = (start + line_length_in(s, line, text) as usize).min(text.len());
        let units = &text[start..end];
        let width = |run: &[u16]| measure.width(s, run);
        let origin = layout.origin(style, width(units)) - s.scroll_x;
        let at = if s.multiline() {
            nearest(units, origin, x, &width)
        } else {
            let mask = if s.mask() != 0 {
                width(&units[..units.len().min(1)])
            } else {
                0
            };
            single_hit(units, origin, (layout.left, layout.right), x, mask, &width)
        };
        (start as u32 + at, line)
    })
    .unwrap_or(fallback)
}

/// EM_CHARFROMPOS: the unit at lParam's client point in the low word, its line in the high.
pub(super) fn char_from_pos(window: usize, s: &State, lparam: u32) -> i32 {
    let (x, y) = point(lparam);
    let (at, line) = unit_at(window, s, x, y);
    ((line & 0xFFFF) << 16 | (at & 0xFFFF)) as i32
}

/// A single-line edit's first unit shown (its EM_GETFIRSTVISIBLELINE): the first whose left edge
/// is inside the formatting rectangle. The last error is left as it was: Windows 2000 keeps the
/// unit (ichScreenStart) and reads no text for it.
pub(super) fn first_shown(window: usize, s: &State) -> u32 {
    let Some(measure) = Measure::new(window, s.font) else {
        return 0;
    };
    let layout = Layout::of(window, s, &measure);
    let style = style(window);
    let kept = imports::last_error();
    let first = with_text(s, |text| {
        let width = |run: &[u16]| measure.width(s, run);
        let origin = layout.origin(style, width(text)) - s.scroll_x;
        (0..=text.len())
            .find(|&i| origin + width(&text[..i]) >= layout.left)
            .unwrap_or(text.len()) as u32
    });
    imports::set_last_error(kept);
    first.unwrap_or(0)
}

// --- Words ---------------------------------------------------------------------------------------

/// Whether `unit` is a blank, which separates words (the default word break's spaces and tabs).
fn blank(unit: u16) -> bool {
    unit == SPACE || unit == TAB
}

/// The word a double-click at boundary `at` selects in the line `line` (see the module notes): the
/// word on the character after `at` (the line's last at its end), with the blanks after it; the
/// blanks a line starts with are a word of their own.
fn word_around(line: &[u16], at: usize) -> (usize, usize) {
    if line.is_empty() {
        return (0, 0);
    }
    let at = at.min(line.len() - 1);
    let mut start = at;
    while start > 0 && blank(line[start - 1]) && blank(line[at]) {
        start -= 1;
    }
    while start > 0 && !blank(line[start - 1]) {
        start -= 1;
    }
    let mut end = at;
    while end < line.len() && !blank(line[end]) {
        end += 1;
    }
    while end < line.len() && blank(line[end]) {
        end += 1;
    }
    (start, end)
}

/// The word around unit `at` of the edit's text, as text offsets.
fn word_at(s: &State, at: u32) -> (u32, u32) {
    let line = line_of(s, at);
    let start = line_start(s, line);
    with_text(s, |text| {
        let end = (start + line_length_in(s, line, text)) as usize;
        let (from, to) = word_around(
            &text[start as usize..end.min(text.len())],
            (at - start) as usize,
        );
        (start + from as u32, start + to as u32)
    })
    .unwrap_or((at, at))
}

/// A drag by words to `at`: the double-click's word kept, the selection reaching from it to the
/// word at `at`, the caret at its far end.
fn reach_words(s: &mut State, at: u32, word: (u32, u32)) {
    let (min, max, caret) = if at >= s.word_max {
        (s.word_min, word.1, word.1)
    } else if at < s.word_min {
        (word.0, s.word_max, word.0)
    } else {
        (s.word_min, s.word_max, s.word_max)
    };
    s.sel_min = min;
    s.sel_max = max;
    s.caret = caret;
}

// --- The messages --------------------------------------------------------------------------------

/// WM_LBUTTONDOWN (WM_LBUTTONDBLCLK for `double`), its MK_ flags `keys` and client point `lparam`.
pub(super) fn press(window: usize, keys: u32, lparam: u32, double: bool) {
    let Some(mut s) = load(window) else {
        return;
    };
    if !s.focused() && !double {
        let style = style(window);
        if style & ES_NOHIDESEL == 0 {
            s.sel_min = s.caret;
            s.sel_max = s.caret;
            store(window, &s);
        }
        crate::focus::set_focus(window);
        if style & ES_COMBOBOX != 0 {
            return;
        }
        match load(window) {
            Some(now) if now.focused() => s = now,
            _ => return,
        }
    }
    let (x, y) = point(lparam);
    let at = unit_at(window, &s, x, y).0.min(s.length);
    if double {
        let word = word_at(&s, at);
        if keys & MK_SHIFT != 0 {
            let to = if at < s.sel_min { word.0 } else { word.1 };
            reach(&mut s, to, true);
        } else {
            s.sel_min = word.0;
            s.sel_max = word.1;
            s.caret = word.1;
        }
        (s.word_min, s.word_max) = word;
        s.flags |= WORDS;
    } else {
        reach(&mut s, at, keys & MK_SHIFT != 0);
        s.flags &= !WORDS;
    }
    s.flags |= MOUSE_DOWN;
    s.mouse = lparam;
    store(window, &s);
    if crate::mouse::get_capture() != window {
        crate::mouse::set_capture(window);
    }
    update_view(window);
}

/// WM_MOUSEMOVE to the client point `lparam` (the auto-scroll timer's replay too): while the
/// button is down, the selection reaches there, and the timer runs while the point is past the
/// formatting rectangle.
pub(super) fn drag(window: usize, lparam: u32) {
    let Some(mut s) = load(window) else {
        return;
    };
    if s.flags & MOUSE_DOWN == 0 {
        return;
    }
    let before = (s.sel_min, s.sel_max, s.caret);
    let (x, y) = point(lparam);
    let at = unit_at(window, &s, x, y).0.min(s.length);
    if s.flags & WORDS != 0 {
        let word = word_at(&s, at);
        reach_words(&mut s, at, word);
    } else {
        reach(&mut s, at, true);
    }
    s.mouse = lparam;
    let past = past_edge(window, &s, x, y);
    if past > 0 {
        let period = SCROLL_PERIOD
            .saturating_sub(SCROLL_PER_PIXEL.saturating_mul(past))
            .max(SCROLL_LEAST);
        if imports::set_timer(window, SCROLL_TIMER, period, 0).is_ok() {
            s.flags |= SCROLLING;
        }
    } else if s.flags & SCROLLING != 0 {
        let _ = imports::kill_timer(window, SCROLL_TIMER);
        s.flags &= !SCROLLING;
    }
    store(window, &s);
    if (s.sel_min, s.sel_max, s.caret) != before || past > 0 {
        update_view(window);
    }
}

/// How far, in pixels, the client point (`x`, `y`) is past the formatting rectangle the way the
/// edit scrolls by itself: sideways for a single-line edit, above or below the whole lines shown
/// for a multiline one; 0 inside.
fn past_edge(window: usize, s: &State, x: i32, y: i32) -> u32 {
    let Some(measure) = Measure::new(window, s.font) else {
        return 0;
    };
    let layout = Layout::of(window, s, &measure);
    let past = if s.multiline() {
        let bottom = layout.top + layout.visible_lines() as i32 * layout.line;
        (layout.top - y).max(y - bottom)
    } else {
        (layout.left - x).max(x - layout.right)
    };
    past.max(0) as u32
}

/// The auto-scroll timer: the last point moved to again while the button is down; the timer
/// stopped otherwise.
pub(super) fn tick(window: usize) {
    match load(window) {
        Some(s) if s.flags & MOUSE_DOWN != 0 => drag(window, s.mouse),
        _ => {
            let _ = imports::kill_timer(window, SCROLL_TIMER);
        }
    }
}

/// The press ended: WM_LBUTTONUP (`release`: the capture let go too) or WM_CAPTURECHANGED.
pub(super) fn end_press(window: usize, release: bool) {
    let Some(mut s) = load(window) else {
        return;
    };
    if s.flags & MOUSE_DOWN == 0 {
        return;
    }
    let scrolling = s.flags & SCROLLING != 0;
    s.flags &= !(MOUSE_DOWN | WORDS | SCROLLING);
    store(window, &s);
    if scrolling {
        let _ = imports::kill_timer(window, SCROLL_TIMER);
    }
    if release {
        crate::mouse::release_capture();
    }
}

/// WM_MOUSEWHEEL of a multiline edit: whether it was the edit's (not with Shift or Ctrl).
pub(super) fn wheel(window: usize, wparam: u32) -> bool {
    if wparam & (MK_SHIFT | MK_CONTROL) != 0 {
        return false;
    }
    let Some(mut s) = load(window) else {
        return true;
    };
    s.wheel_rest -= i32::from((wparam >> 16) as u16 as i16);
    let notches = s.wheel_rest / WHEEL_DELTA;
    s.wheel_rest %= WHEEL_DELTA;
    store(window, &s);
    if notches != 0 {
        let shown = visible_lines(window, &s).unwrap_or(1);
        let per_notch = WHEEL_SCROLL_LINES.min(shown.saturating_sub(1)).max(1);
        scroll_lines(window, &mut s, notches * per_notch as i32);
    }
    true
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;

    /// Eight pixels a unit, as the host's font.
    fn eight(run: &[u16]) -> i32 {
        8 * run.len() as i32
    }

    /// The nearest boundary, a tie to the left, the line's end past it.
    #[test]
    fn the_nearest_boundary() {
        let line = wide("abcdef");
        assert_eq!(nearest(&line, 10, 0, &eight), 0);
        assert_eq!(nearest(&line, 10, 21, &eight), 1, "a quarter into b");
        assert_eq!(
            nearest(&line, 10, 22, &eight),
            1,
            "b's middle: the tie to the left"
        );
        assert_eq!(nearest(&line, 10, 23, &eight), 2);
        assert_eq!(nearest(&line, 10, 500, &eight), 6);
        assert_eq!(nearest(&[], 10, 50, &eight), 0);
    }

    /// A single-line edit's point past either side of the rectangle is one unit past what shows; a
    /// password's is the unit it falls on.
    #[test]
    fn a_single_line_reaches_one_past_what_shows() {
        let line = wide("0123456789abcdefghij");
        // The rectangle from 2 to 82 (ten units), the text scrolled by 40 (five units).
        let origin = 2 - 40;
        assert_eq!(single_hit(&line, origin, (2, 82), 0, 0, &eight), 4);
        assert_eq!(single_hit(&line, origin, (2, 82), 200, 0, &eight), 16);
        assert_eq!(single_hit(&line, 2, (2, 82), -5, 0, &eight), 0);
        assert_eq!(single_hit(&line, 2, (2, 200), 300, 0, &eight), 20);
        assert_eq!(single_hit(&line, 2, (2, 82), 23, 0, &eight), 3);
        assert_eq!(
            single_hit(&line, 2, (2, 82), 23, 8, &eight),
            2,
            "the password's floor"
        );
    }

    /// A multiline edit's line under the point; above the rectangle the one before the first shown,
    /// below the whole lines the one after the last shown.
    #[test]
    fn a_multiline_line_under_the_point() {
        // Lines 16 high from 1, four shown from line 2, ten lines.
        assert_eq!(line_at(2, 10, 4, 1, 16, 1), 2);
        assert_eq!(line_at(2, 10, 4, 1, 16, 40), 4);
        assert_eq!(line_at(2, 10, 4, 1, 16, -3), 1);
        assert_eq!(line_at(0, 10, 4, 1, 16, -3), 0);
        assert_eq!(line_at(2, 10, 4, 1, 16, 70), 6);
        assert_eq!(line_at(7, 10, 4, 1, 16, 70), 9);
        assert_eq!(
            line_at(0, 3, 4, 1, 16, 40),
            2,
            "past the last line: the last"
        );
    }

    /// A double-click's word: its characters and the blanks after them; punctuation inside it.
    #[test]
    fn a_word_and_its_blanks() {
        let line = wide("alpha beta, gamma.delta  epsilon");
        assert_eq!(word_around(&line, 7), (6, 12));
        assert_eq!(word_around(&line, 6), (6, 12));
        assert_eq!(word_around(&line, 14), (12, 25));
        assert_eq!(
            word_around(&line, 23),
            (12, 25),
            "in the blanks after a word"
        );
        assert_eq!(
            word_around(&line, 32),
            (25, 32),
            "the line's end: its last word"
        );
        assert_eq!(word_around(&line, 0), (0, 6));
        assert_eq!(word_around(&wide("  lead"), 1), (0, 2));
        assert_eq!(word_around(&[], 0), (0, 0));
    }

    /// A drag by words keeps the double-clicked word and reaches to the word under the point.
    #[test]
    fn a_drag_by_words() {
        let mut s = State {
            length: 32,
            word_min: 6,
            word_max: 12,
            ..State::default()
        };
        reach_words(&mut s, 27, (25, 32));
        assert_eq!((s.sel_min, s.sel_max, s.caret), (6, 32, 32));
        reach_words(&mut s, 2, (0, 6));
        assert_eq!((s.sel_min, s.sel_max, s.caret), (0, 12, 0));
        reach_words(&mut s, 8, (6, 12));
        assert_eq!((s.sel_min, s.sel_max, s.caret), (6, 12, 12));
    }

    /// Shift's extension reaches from the anchor, the end the caret is not at.
    #[test]
    fn shift_reaches_from_the_anchor() {
        let mut s = State {
            length: 20,
            sel_min: 3,
            sel_max: 3,
            caret: 3,
            ..State::default()
        };
        reach(&mut s, 8, true);
        assert_eq!((s.sel_min, s.sel_max, s.caret), (3, 8, 8));
        reach(&mut s, 1, true);
        assert_eq!((s.sel_min, s.sel_max, s.caret), (1, 3, 1));
        // EM_SETSEL(5, 2): the caret at 2, the anchor 5.
        s.sel_min = 2;
        s.sel_max = 5;
        s.caret = 2;
        reach(&mut s, 7, true);
        assert_eq!((s.sel_min, s.sel_max, s.caret), (5, 7, 7));
    }

    /// A press, a drag and a release on an edit with no window behind it: the press takes the
    /// capture's flag, the drag keeps the anchor, the release drops the flag; a turn of the wheel
    /// less than a notch is kept for the next.
    #[test]
    fn a_press_drag_and_release() {
        let window = 0x7_00A0;
        crate::edit::testkit::edit_with(window, "alpha beta");
        let mut s = load(window).unwrap();
        s.flags |= crate::edit::FOCUSED;
        s.caret = 2;
        s.sel_min = 2;
        s.sel_max = 2;
        store(window, &s);
        // Nothing measures on the host (every width 0): the point is at the line's start, and the
        // double-click selects the word there.
        press(window, 0, 0, true);
        let s = load(window).unwrap();
        assert_eq!((s.sel_min, s.sel_max, s.caret), (0, 6, 6));
        assert_ne!(s.flags & MOUSE_DOWN, 0);
        end_press(window, false);
        assert_eq!(load(window).unwrap().flags & (MOUSE_DOWN | WORDS), 0);
        assert!(wheel(window, (60u32 << 16) | 0));
        assert_eq!(load(window).unwrap().wheel_rest, -60);
        assert!(!wheel(window, (120u32 << 16) | MK_CONTROL));
        crate::edit::wndproc::destroy(window);
    }
}
