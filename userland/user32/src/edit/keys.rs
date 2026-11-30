//! The selection, the caret keys (WM_KEYDOWN) and typing (WM_CHAR).

use rtl::user::{
    VK_CONTROL,
    VK_DELETE,
    VK_DOWN,
    VK_END,
    VK_HOME,
    VK_INSERT,
    VK_LEFT,
    VK_RETURN,
    VK_RIGHT,
    VK_SHIFT,
    VK_UP,
    WM_KEYDOWN,
    WM_NEXTDLGCTL,
};

use super::change::{changed, delete, replace, undo};
use super::clip::{copy, cut, paste};
use super::text::{line_length, line_length_in, line_of, line_start, with_case, with_text};
use super::view::{parent_of, point_of, style, update_view, Layout, Measure};
use super::{
    load,
    store,
    State,
    CR,
    ES_NUMBER,
    ES_READONLY,
    ES_WANTRETURN,
    IN_DIALOG,
    LF,
    SPACE,
    TAB,
};
use crate::dialog::{DC_HASDEFID, DM_GETDEFID};
use crate::{imports, message};

/// EM_SETSEL's selection of `s` (see the module notes).
pub(super) fn select(s: &mut State, start: i32, end: i32) {
    if start == -1 {
        s.sel_min = s.caret;
        s.sel_max = s.caret;
        return;
    }
    let start = (start as u32).min(s.length);
    let end = (end as u32).min(s.length);
    s.sel_min = start.min(end);
    s.sel_max = start.max(end);
    s.caret = end;
}

/// The unit before `at`, a CR LF taken whole.
fn step_back(text: &[u16], at: u32) -> u32 {
    let at = at as usize;
    if at >= 2 && text[at - 2] == CR && text[at - 1] == LF {
        (at - 2) as u32
    } else {
        at.saturating_sub(1) as u32
    }
}

/// The unit after `at`, a CR LF taken whole.
fn step_on(text: &[u16], at: u32) -> u32 {
    let at = at as usize;
    if at + 1 < text.len() && text[at] == CR && text[at + 1] == LF {
        (at + 2) as u32
    } else {
        (at + 1).min(text.len()) as u32
    }
}

/// Whether `unit` separates words.
fn is_space(unit: u16) -> bool {
    matches!(unit, SPACE | TAB | CR | LF)
}

/// The start of the word before `at`.
fn word_back(text: &[u16], at: u32) -> u32 {
    let mut at = at as usize;
    while at > 0 && is_space(text[at - 1]) {
        at -= 1;
    }
    while at > 0 && !is_space(text[at - 1]) {
        at -= 1;
    }
    at as u32
}

/// The start of the word after `at`.
fn word_on(text: &[u16], at: u32) -> u32 {
    let mut at = at as usize;
    while at < text.len() && !is_space(text[at]) {
        at += 1;
    }
    while at < text.len() && is_space(text[at]) {
        at += 1;
    }
    at as u32
}

/// Whether the key `vk` is down.
pub(super) fn down(vk: i32) -> bool {
    crate::keyboard::get_key_state(vk) < 0
}

/// The caret moved to `to`, the selection extended from its other end when `extend`, collapsed
/// there otherwise.
fn move_caret(window: usize, s: &mut State, to: u32, extend: bool) {
    reach(s, to, extend);
    store(window, s);
    update_view(window);
}

/// [`move_caret`]'s selection: the caret at `to`, the selection reaching there from its other end
/// (the anchor) when `extend`, collapsed there otherwise.
pub(super) fn reach(s: &mut State, to: u32, extend: bool) {
    let to = to.min(s.length);
    if extend {
        let anchor = if s.caret == s.sel_min {
            s.sel_max
        } else {
            s.sel_min
        };
        s.sel_min = anchor.min(to);
        s.sel_max = anchor.max(to);
    } else {
        s.sel_min = to;
        s.sel_max = to;
    }
    s.caret = to;
}

/// The unit on line `line` nearest the caret's x on its own line (Up and Down).
fn same_column(window: usize, s: &State, line: u32) -> u32 {
    let Some(measure) = Measure::new(window, s.font) else {
        return line_start(s, line);
    };
    let layout = Layout::of(window, s, &measure);
    let style = style(window);
    with_text(s, |text| {
        let mut state = *s;
        let (x, _) = point_of(&mut state, style, &measure, &layout, text, s.caret, false);
        let start = line_start(s, line) as usize;
        let length = line_length_in(s, line, text) as usize;
        let units = &text[start..start + length];
        let origin = layout.origin(style, measure.width(s, units)) - s.scroll_x;
        let mut best = 0;
        for at in 0..=length {
            if origin + measure.width(s, &units[..at]) <= x {
                best = at;
            }
        }
        (start + best) as u32
    })
    .unwrap_or_else(|| line_start(s, line))
}

/// WM_KEYDOWN: the caret keys and Delete; whether the key was the edit's.
pub(super) fn key(window: usize, vk: u32) -> bool {
    let Some(mut s) = load(window) else {
        return false;
    };
    let (shift, control) = (down(VK_SHIFT as i32), down(VK_CONTROL as i32));
    let line = line_of(&s, s.caret);
    let to = match vk {
        VK_LEFT | VK_RIGHT if !shift && s.sel_min != s.sel_max && !control => {
            if vk == VK_LEFT {
                s.sel_min
            } else {
                s.sel_max
            }
        }
        VK_LEFT | VK_RIGHT => with_text(&s, |text| match (vk, control) {
            (VK_LEFT, false) => step_back(text, s.caret),
            (VK_LEFT, true) => word_back(text, s.caret),
            (_, false) => step_on(text, s.caret),
            _ => word_on(text, s.caret),
        })
        .unwrap_or(s.caret),
        VK_UP | VK_DOWN if !s.multiline() => {
            return key(window, if vk == VK_UP { VK_LEFT } else { VK_RIGHT });
        }
        VK_UP if line == 0 => s.caret,
        VK_UP => same_column(window, &s, line - 1),
        VK_DOWN if line + 1 >= s.line_count() => s.caret,
        VK_DOWN => same_column(window, &s, line + 1),
        VK_HOME if control => 0,
        VK_HOME => line_start(&s, line),
        VK_END if control => s.length,
        VK_END => line_start(&s, line) + line_length(&s, line),
        VK_DELETE => {
            if shift {
                cut(window);
            } else if style(window) & ES_READONLY == 0 {
                let (start, end) = if s.sel_min != s.sel_max {
                    (s.sel_min, s.sel_max)
                } else {
                    let next = with_text(&s, |text| step_on(text, s.caret)).unwrap_or(s.caret);
                    (s.caret, next)
                };
                delete(window, start, end, true);
            }
            return true;
        }
        VK_INSERT if shift => {
            paste(window);
            return true;
        }
        VK_INSERT if control => {
            copy(window);
            return true;
        }
        VK_RETURN if wants_no_return(window, &s) && !control => {
            enter_to_default(window);
            return true;
        }
        _ => return false,
    };
    move_caret(window, &mut s, to, shift);
    true
}

/// Whether the edit is a multiline one in a dialog without ES_WANTRETURN: its Enter is the
/// dialog's.
fn wants_no_return(window: usize, s: &State) -> bool {
    s.multiline() && s.flags & IN_DIALOG != 0 && style(window) & ES_WANTRETURN == 0
}

/// Enter in a multiline edit that does not want it: the dialog's default button given the focus
/// (WM_NEXTDLGCTL) and the key posted to it.
fn enter_to_default(window: usize) {
    let dialog = parent_of(window);
    if dialog == 0 {
        return;
    }
    let default = message::send(dialog, DM_GETDEFID, 0, 0).unwrap_or(0) as u32;
    if default >> 16 != DC_HASDEFID {
        return;
    }
    let button = crate::dialog::get_dlg_item(dialog, (default & 0xFFFF) as i32);
    if button == 0 {
        return;
    }
    let _ = message::send(dialog, WM_NEXTDLGCTL, button as u32, 1);
    let _ = imports::post_message(button, WM_KEYDOWN, VK_RETURN, 0);
}

/// WM_CHAR: a typed character (see the module notes); Backspace; Ctrl+Z, Ctrl+X, Ctrl+C and
/// Ctrl+V.
pub(super) fn typed(window: usize, unit: u16) {
    let style = style(window);
    match unit {
        0x1A => {
            undo(window);
            return;
        }
        0x18 => return cut(window),
        0x03 => return copy(window),
        0x16 => return paste(window),
        _ => {}
    }
    if style & ES_READONLY != 0 {
        return;
    }
    let Some(mut s) = load(window) else {
        return;
    };
    if unit == 0x08 {
        let (start, end) = if s.sel_min != s.sel_max {
            (s.sel_min, s.sel_max)
        } else {
            let before = with_text(&s, |text| step_back(text, s.caret)).unwrap_or(s.caret);
            (before, s.caret)
        };
        delete(window, start, end, true);
        return;
    }
    if unit == CR && wants_no_return(window, &s) {
        return;
    }
    let crlf = [CR, LF];
    let one = [unit];
    let new: &[u16] = match unit {
        CR | LF if s.multiline() => &crlf,
        TAB if s.multiline() => &one,
        0x00..=0x1F | 0x7F => return,
        _ if style & ES_NUMBER != 0 && !(0x30..=0x39).contains(&unit) => return,
        _ => &one,
    };
    let change =
        with_case(style, new, |new| replace(window, &mut s, new, true, true)).unwrap_or_default();
    store(window, &s);
    changed(window, change);
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::edit::messages::length_of_line;
    use crate::edit::testkit::{edit_with, text_of};
    use crate::edit::wndproc::{create, destroy};
    use crate::edit::MULTILINE;

    /// EM_SETSEL's ends: ordered, -1 as the end, a start of -1 deselecting at the caret.
    #[test]
    fn selections_are_ordered_and_clamped() {
        let mut s = State {
            length: 11,
            ..State::default()
        };
        select(&mut s, 4, 1);
        assert_eq!((s.sel_min, s.sel_max, s.caret), (1, 4, 1));
        select(&mut s, 0, -1);
        assert_eq!((s.sel_min, s.sel_max, s.caret), (0, 11, 11));
        select(&mut s, -1, 0);
        assert_eq!((s.sel_min, s.sel_max), (11, 11));
        select(&mut s, 2, 99);
        assert_eq!((s.sel_min, s.sel_max), (2, 11));
    }

    /// The caret keys step over a CR LF whole, and by words with Ctrl.
    #[test]
    fn steps_and_words() {
        let text = wide("ab\r\ncd ef");
        assert_eq!(step_back(&text, 4), 2);
        assert_eq!(step_on(&text, 2), 4);
        assert_eq!(step_on(&text, 9), 9);
        assert_eq!(word_back(&text, 9), 7);
        assert_eq!(word_on(&text, 4), 7);
    }

    /// Typed text past the limit is cut; Backspace takes a CR LF whole; the lines follow.
    #[test]
    fn typing_against_the_limit() {
        let window = 0x7_0020;
        edit_with(window, "");
        let mut s = load(window).unwrap();
        s.limit = 5;
        store(window, &s);
        for unit in wide("abcdefg") {
            typed(window, unit);
        }
        assert_eq!(text_of(window), "abcde");
        destroy(window);

        let window = 0x7_0030;
        assert!(create(window));
        let mut s = load(window).unwrap();
        s.flags |= MULTILINE;
        store(window, &s);
        for unit in wide("ab\rcd") {
            typed(window, unit);
        }
        assert_eq!(text_of(window), "ab\r\ncd");
        let s = load(window).unwrap();
        assert_eq!(s.line_count(), 2);
        assert_eq!(line_length(&s, 0), 2);
        assert_eq!(length_of_line(&s, u32::MAX), 2);
        typed(window, 0x08);
        typed(window, 0x08);
        typed(window, 0x08);
        assert_eq!(text_of(window), "ab");
        assert_eq!(load(window).unwrap().line_count(), 1);
        assert_eq!(undo(window), 1, "the Backspaces are one record");
        assert_eq!(text_of(window), "ab\r\ncd");
        destroy(window);
    }

    /// Enter typed into a multiline edit a dialog asked about (no ES_WANTRETURN) is the dialog's,
    /// not a line; outside a dialog it is a line.
    #[test]
    fn enter_in_a_dialog_is_no_line() {
        let window = 0x7_0060;
        assert!(create(window));
        let mut s = load(window).unwrap();
        s.flags |= MULTILINE;
        store(window, &s);
        typed(window, u16::from(b'a'));
        typed(window, CR);
        assert_eq!(text_of(window), "a\r\n");
        let mut s = load(window).unwrap();
        s.flags |= IN_DIALOG;
        store(window, &s);
        typed(window, CR);
        assert_eq!(text_of(window), "a\r\n");
        destroy(window);
    }
}
