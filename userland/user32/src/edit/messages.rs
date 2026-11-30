//! The EM_ messages, EM_GETLINE and an ANSI edit's EM_GETHANDLE.

use core::ffi::CStr;

use rtl::edge::{In, Out, OutBuf};
use rtl::gdi::Rect;
use rtl::window::GWL_STYLE;

use super::change::replace_selection;
use super::keys::select;
use super::mouse;
use super::text::{
    empty_undo,
    line_length,
    line_of,
    line_start,
    splice,
    with_param_text,
    with_text,
};
use super::view::{
    invalidate,
    point_of,
    scroll_lines,
    style,
    update_view,
    visible_lines,
    Layout,
    Measure,
};
use super::{
    store,
    unsupported,
    State,
    EC_LEFTMARGIN,
    EC_RIGHTMARGIN,
    EM_CANUNDO,
    EM_CHARFROMPOS,
    EM_EMPTYUNDOBUFFER,
    EM_FIRST,
    EM_GETFIRSTVISIBLELINE,
    EM_GETHANDLE,
    EM_GETLIMITTEXT,
    EM_GETLINE,
    EM_GETLINECOUNT,
    EM_GETMARGINS,
    EM_GETMODIFY,
    EM_GETPASSWORDCHAR,
    EM_GETRECT,
    EM_GETSEL,
    EM_LAST,
    EM_LIMITTEXT,
    EM_LINEFROMCHAR,
    EM_LINEINDEX,
    EM_LINELENGTH,
    EM_LINESCROLL,
    EM_POSFROMCHAR,
    EM_REPLACESEL,
    EM_SCROLL,
    EM_SCROLLCARET,
    EM_SETMARGINS,
    EM_SETMODIFY,
    EM_SETPASSWORDCHAR,
    EM_SETREADONLY,
    EM_SETSEL,
    ES_PASSWORD,
    ES_READONLY,
    MODIFIED,
    MULTI_MOST,
    SB_LINEDOWN,
    SB_LINEUP,
    SB_PAGEDOWN,
    SB_PAGEUP,
    SINGLE_MOST,
};
use crate::imports::{LocalLocked, LMEM_MOVEABLE, LMEM_ZEROINIT};
use crate::{imports, message, procedure};

/// EM_GETLINE: line `line` (a single-line edit's text, whatever the line) into the buffer at
/// `buffer`, whose first unit (byte pair, for `ansi`) is its size: the units (bytes) copied; see
/// the module notes.
fn get_line(s: &State, line: u32, buffer: usize, ansi: bool) -> i32 {
    if buffer == 0 {
        return 0;
    }
    let (start, length) = if s.multiline() {
        if line >= s.line_count() {
            imports::set_last_error(crate::ERROR_INVALID_PARAMETER);
            return 0;
        }
        (line_start(s, line), line_length(s, line))
    } else {
        (0, s.length)
    };
    if length == 0 {
        return 0;
    }
    // SAFETY: EM_GETLINE's lParam as its sender hands it over: a buffer whose first unit holds its
    // size.
    let room = unsafe { In::new(buffer as *const u16) }.read() as usize;
    let terminated = !s.multiline();
    with_text(s, |text| {
        let units = &text[start as usize..(start + length) as usize];
        if ansi {
            // SAFETY: as above, of `room` bytes.
            let mut out = unsafe { OutBuf::new(buffer as *mut u8, room) };
            let mut bytes = [0u8; 512];
            let mut written = 0;
            for chunk in units.chunks(bytes.len() / 2) {
                if written == room {
                    break;
                }
                let made = imports::unicode_to_multi_byte(&mut bytes, chunk);
                let count = made.min(room - written);
                out.put_at(written, &bytes[..count]);
                written += count;
            }
            if terminated && written < room {
                out.set(written, 0);
            }
            written as i32
        } else {
            // SAFETY: as above, of `room` units.
            let mut out = unsafe { OutBuf::new(buffer as *mut u16, room) };
            let count = units.len().min(room);
            out.put(&units[..count]);
            if terminated && count < room {
                out.set(count, 0);
            }
            count as i32
        }
    })
    .unwrap_or(0)
}

/// EM_LINELENGTH of `at` (see the module notes; -1: the selection's lines).
pub(super) fn length_of_line(s: &State, at: u32) -> u32 {
    if !s.multiline() {
        return s.length;
    }
    if at != u32::MAX {
        return line_length(s, line_of(s, at.min(s.length)));
    }
    let (first, last) = (line_of(s, s.sel_min), line_of(s, s.sel_max));
    if first == last {
        return line_length(s, first) - (s.sel_max - s.sel_min);
    }
    let before = s.sel_min - line_start(s, first);
    let after = line_length(s, last) - (s.sel_max - line_start(s, last));
    before + after
}

/// An ANSI edit's EM_GETHANDLE: its text narrow and terminated, in a movable block of its own,
/// the same block each time, written anew (the edit keeps its text wide); 0 when there is no room.
fn narrow_handle(window: usize, s: &mut State) -> usize {
    let wanted = 2 * s.length as usize + 2;
    let block = if s.narrow == 0 {
        imports::local_alloc(LMEM_MOVEABLE | LMEM_ZEROINIT, wanted)
    } else if imports::local_size(s.narrow) < wanted {
        imports::local_realloc(s.narrow, wanted, LMEM_MOVEABLE | LMEM_ZEROINIT)
    } else {
        Some(s.narrow)
    };
    let Some(block) = block else {
        return 0;
    };
    s.narrow = block;
    store(window, s);
    if let Some(mut locked) = LocalLocked::new(block) {
        let bytes = locked.bytes_mut();
        let _ = with_text(s, |text| {
            let length = imports::unicode_to_multi_byte(&mut bytes[..wanted - 1], text);
            bytes[length] = 0;
        });
    }
    block
}

/// The EM_ messages (and the rest, to the default procedure).
pub(super) fn edit_message(
    window: usize,
    mut s: State,
    message: u32,
    wparam: u32,
    lparam: i32,
    ansi: bool,
) -> i32 {
    let lp = lparam as u32 as usize;
    match message {
        EM_GETSEL => {
            for (at, value) in [(wparam as usize, s.sel_min), (lp, s.sel_max)] {
                if at != 0 {
                    // SAFETY: EM_GETSEL's wParam and lParam as their sender hands them over: the
                    // addresses of DWORDs (or none).
                    unsafe { Out::new(at as *mut u32) }.set(value);
                }
            }
            if s.sel_max > 0xFFFF {
                -1
            } else {
                (s.sel_max << 16 | s.sel_min) as i32
            }
        }
        EM_SETSEL => {
            select(&mut s, wparam as i32, lparam);
            store(window, &s);
            update_view(window);
            1
        }
        EM_REPLACESEL => {
            let _ = with_param_text(lp, ansi, |units| {
                replace_selection(window, units, wparam != 0)
            });
            1
        }
        EM_LIMITTEXT => {
            s.limit = match (wparam, s.multiline()) {
                (0, true) => MULTI_MOST,
                (0, false) => SINGLE_MOST,
                (limit, _) => limit,
            };
            store(window, &s);
            1
        }
        EM_GETLIMITTEXT => s.limit as i32,
        EM_GETLINECOUNT => s.line_count() as i32,
        EM_LINEINDEX => {
            if !s.multiline() {
                return 0;
            }
            let line = if wparam == u32::MAX {
                line_of(&s, s.caret)
            } else {
                wparam
            };
            if line >= s.line_count() {
                imports::set_last_error(crate::ERROR_INVALID_PARAMETER);
                return -1;
            }
            line_start(&s, line) as i32
        }
        EM_LINELENGTH => length_of_line(&s, wparam) as i32,
        EM_LINEFROMCHAR => {
            let at = if wparam == u32::MAX {
                if s.sel_min == s.sel_max {
                    s.caret
                } else {
                    s.sel_min
                }
            } else {
                wparam.min(s.length)
            };
            line_of(&s, at) as i32
        }
        EM_GETLINE => get_line(&s, wparam, lp, ansi),
        EM_CANUNDO => s.can_undo() as i32,
        EM_EMPTYUNDOBUFFER => {
            empty_undo(&mut s);
            store(window, &s);
            1
        }
        EM_GETMODIFY => (s.flags & MODIFIED != 0) as i32,
        EM_SETMODIFY => {
            if wparam != 0 {
                s.flags |= MODIFIED;
            } else {
                s.flags &= !MODIFIED;
            }
            store(window, &s);
            1
        }
        EM_SETREADONLY => {
            let style = style(window);
            let style = if wparam != 0 {
                style | ES_READONLY
            } else {
                style & !ES_READONLY
            };
            let _ = imports::set_window_long(window, GWL_STYLE, style, false);
            invalidate(window);
            1
        }
        EM_SETPASSWORDCHAR => {
            let unit = if ansi {
                procedure::char_to_wide(EM_SETPASSWORDCHAR, wparam)
            } else {
                wparam
            };
            s.password = unit & 0xFFFF;
            store(window, &s);
            let style = style(window);
            let style = if s.password != 0 {
                style | ES_PASSWORD
            } else {
                style & !ES_PASSWORD
            };
            let _ = imports::set_window_long(window, GWL_STYLE, style, false);
            invalidate(window);
            1
        }
        EM_GETPASSWORDCHAR if ansi => {
            procedure::char_to_narrow(EM_SETPASSWORDCHAR, s.password) as i32
        }
        EM_GETPASSWORDCHAR => s.password as i32,
        EM_SETMARGINS => {
            // EC_USEFONTINFO (any negative value): the font's overhang past its cells, as far as
            // half a character; a raster font, as the system font is, has none.
            let margin = |value: u32| {
                if value as u16 as i16 >= 0 {
                    value & 0xFFFF
                } else {
                    0
                }
            };
            if wparam & EC_LEFTMARGIN != 0 {
                s.left_margin = margin(lparam as u32);
            }
            if wparam & EC_RIGHTMARGIN != 0 {
                s.right_margin = margin(lparam as u32 >> 16);
            }
            store(window, &s);
            invalidate(window);
            0
        }
        EM_GETMARGINS => (s.right_margin << 16 | s.left_margin) as i32,
        EM_LINESCROLL => {
            if !s.multiline() {
                return 0;
            }
            if wparam != 0 {
                unsupported(c"user32 Edit: EM_LINESCROLL sideways not yet implemented\n");
            }
            if lparam != 0 {
                scroll_lines(window, &mut s, lparam);
            }
            1
        }
        EM_SCROLL => {
            if !s.multiline() {
                return 0;
            }
            let page = visible_lines(window, &s).map_or(1, |shown| shown.saturating_sub(1).max(1));
            let lines = match wparam {
                SB_LINEUP => -1,
                SB_LINEDOWN => 1,
                SB_PAGEUP => -(page as i32),
                SB_PAGEDOWN => page as i32,
                _ => return 0,
            };
            let moved = scroll_lines(window, &mut s, lines);
            (1 << 16 | (moved as u32 & 0xFFFF)) as i32
        }
        EM_GETFIRSTVISIBLELINE if s.multiline() => s.top_line as i32,
        // A single-line edit's first character shown.
        EM_GETFIRSTVISIBLELINE => mouse::first_shown(window, &s) as i32,
        EM_CHARFROMPOS => mouse::char_from_pos(window, &s, lp as u32),
        EM_SCROLLCARET => {
            update_view(window);
            1
        }
        EM_GETHANDLE if !s.multiline() => 0,
        EM_GETHANDLE if ansi => narrow_handle(window, &mut s) as i32,
        EM_GETHANDLE => {
            // The text's block, terminated past its text, as Windows 2000 hands it over.
            let length = s.length;
            if splice(&mut s, length, length, &[0]) {
                s.length -= 1;
            }
            store(window, &s);
            s.text as i32
        }
        EM_GETRECT => {
            if lp != 0 {
                let rect = Measure::new(window, s.font).map(|measure| {
                    let layout = Layout::of(window, &s, &measure);
                    Rect {
                        left: layout.left,
                        top: layout.top,
                        right: layout.right,
                        bottom: layout.bottom,
                    }
                });
                // SAFETY: EM_GETRECT's lParam as its sender hands it over: a RECT.
                unsafe { Out::new(lp as *mut Rect) }.set(rect.unwrap_or_default());
            }
            0
        }
        EM_POSFROMCHAR => {
            let Some(measure) = Measure::new(window, s.font) else {
                return -1;
            };
            if wparam > s.length {
                return -1;
            }
            let layout = Layout::of(window, &s, &measure);
            let style = style(window);
            let point = with_text(&s, |text| {
                let mut state = s;
                point_of(&mut state, style, &measure, &layout, text, wparam, false)
            })
            .unwrap_or((layout.left, layout.top));
            ((point.1 as u32 & 0xFFFF) << 16 | (point.0 as u32 & 0xFFFF)) as i32
        }
        _ if (EM_FIRST..=EM_LAST).contains(&message) => {
            let mut line = [0u8; 80];
            let text = b"user32 Edit: EM_ message 0x00?? not yet implemented\n";
            line[..text.len()].copy_from_slice(text);
            let hex = b"0123456789ABCDEF";
            line[29] = hex[(message >> 4 & 0xF) as usize];
            line[30] = hex[(message & 0xF) as usize];
            if let Ok(text) = CStr::from_bytes_until_nul(&line) {
                unsupported(text);
            }
            0
        }
        _ => message::default_procedure(window, message, wparam, lparam, ansi),
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::edit::load;
    use crate::edit::testkit::edit_with;
    use crate::edit::wndproc::destroy;

    /// EM_SETMARGINS sets the margins its flags name, a negative value (EC_USEFONTINFO) as the
    /// system font's (none); EM_GETMARGINS answers both (the editctl capture's margins block).
    #[test]
    fn margins_are_set_by_their_flags() {
        let window = 0x7_0040;
        edit_with(window, "Hello");
        let ask = |message, wparam, lparam| {
            edit_message(
                window,
                load(window).unwrap(),
                message,
                wparam,
                lparam,
                false,
            )
        };
        assert_eq!(ask(EM_GETMARGINS, 0, 0), 0);
        assert_eq!(
            ask(EM_SETMARGINS, EC_LEFTMARGIN | EC_RIGHTMARGIN, 5 << 16 | 3),
            0
        );
        assert_eq!(ask(EM_GETMARGINS, 0, 0), 0x0005_0003);
        ask(EM_SETMARGINS, EC_LEFTMARGIN, 9 << 16 | 7);
        ask(EM_SETMARGINS, EC_RIGHTMARGIN, 13 << 16 | 11);
        ask(EM_SETMARGINS, 0, 1 << 16 | 1);
        assert_eq!(ask(EM_GETMARGINS, 0, 0), 0x000D_0007);
        ask(EM_SETMARGINS, EC_LEFTMARGIN | EC_RIGHTMARGIN, -1);
        assert_eq!(ask(EM_GETMARGINS, 0, 0), 0);
        destroy(window);
    }

    /// A narrow EM_SETPASSWORDCHAR's character is taken through the ANSI code page; a narrow
    /// EM_GETPASSWORDCHAR of a wide edit answers it wide (the editctl capture's password block).
    #[test]
    fn a_narrow_password_character_is_converted() {
        let window = 0x7_0050;
        edit_with(window, "secret");
        let s = load(window).unwrap();
        assert_eq!(
            edit_message(window, s, EM_SETPASSWORDCHAR, 0x95, 0, true),
            1
        );
        assert_eq!(load(window).unwrap().password, 0x2022);
        let s = load(window).unwrap();
        assert_eq!(
            edit_message(window, s, EM_GETPASSWORDCHAR, 0, 0, false),
            0x2022
        );
        destroy(window);
    }
}
