//! WM_COPY, WM_CUT, WM_CLEAR and WM_PASTE, through the clipboard's CF_UNICODETEXT.

use rtl::user::CF_UNICODETEXT;

use super::change::{delete, replace_selection};
use super::text::with_text;
use super::view::style;
use super::{load, CR, ES_READONLY, GMEM_MOVEABLE, LF};
use crate::{clipboard, imports};

/// WM_COPY: the selection put on the clipboard as CF_UNICODETEXT (not a password's).
pub(super) fn copy(window: usize) {
    let Some(s) = load(window) else {
        return;
    };
    if s.sel_min == s.sel_max || s.password != 0 {
        return;
    }
    let count = (s.sel_max - s.sel_min) as usize;
    let Some(memory) = imports::global_alloc(GMEM_MOVEABLE, 2 * (count + 1)) else {
        return;
    };
    if let Some(mut locked) = imports::GlobalLocked::new(memory) {
        let out = locked.units_mut();
        let _ = with_text(&s, |text| {
            out[..count].copy_from_slice(&text[s.sel_min as usize..s.sel_max as usize]);
            out[count] = 0;
        });
    }
    if clipboard::open_clipboard(window) == 0 {
        imports::global_free(memory);
        return;
    }
    clipboard::empty_clipboard();
    if clipboard::set_clipboard_data(CF_UNICODETEXT, memory) == 0 {
        imports::global_free(memory);
    }
    clipboard::close_clipboard();
}

/// WM_CUT: the selection copied, then taken out (not from a read-only edit).
pub(super) fn cut(window: usize) {
    copy(window);
    clear(window);
}

/// WM_CLEAR: the selection taken out (not from a read-only edit).
pub(super) fn clear(window: usize) {
    if style(window) & ES_READONLY != 0 {
        return;
    }
    if let Some(s) = load(window) {
        delete(window, s.sel_min, s.sel_max, false);
    }
}

/// WM_PASTE: the clipboard's CF_UNICODETEXT in place of the selection (a single-line edit takes
/// it to its first line break), as EM_REPLACESEL puts it.
pub(super) fn paste(window: usize) {
    if style(window) & ES_READONLY != 0 || clipboard::open_clipboard(window) == 0 {
        return;
    }
    let memory = clipboard::get_clipboard_data(CF_UNICODETEXT);
    let multiline = load(window).is_some_and(|s| s.multiline());
    if let Some(locked) = (memory != 0)
        .then(|| imports::GlobalLocked::new(memory))
        .flatten()
    {
        let units = locked.units();
        let mut length = rtl::cstr::nul_len(units);
        if !multiline {
            length = units[..length]
                .iter()
                .position(|&unit| unit == CR || unit == LF)
                .unwrap_or(length);
        }
        replace_selection(window, &units[..length], true);
    }
    clipboard::close_clipboard();
}
