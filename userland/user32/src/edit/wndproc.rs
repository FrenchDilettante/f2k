//! The procedure: creation and destruction, the focus, WM_GETDLGCODE, WM_GETTEXT, and the
//! messages it hands to the other parts.

use rtl::display::SM_CXBORDER;
use rtl::edge::{In, OutBuf};
use rtl::user::{
    CreateStructW,
    Msg,
    VK_ESCAPE,
    VK_TAB,
    WM_CAPTURECHANGED,
    WM_CHAR,
    WM_CLEAR,
    WM_COPY,
    WM_CREATE,
    WM_CUT,
    WM_ENABLE,
    WM_ERASEBKGND,
    WM_GETDLGCODE,
    WM_GETFONT,
    WM_GETTEXT,
    WM_GETTEXTLENGTH,
    WM_KEYDOWN,
    WM_KILLFOCUS,
    WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN,
    WM_LBUTTONUP,
    WM_MOUSEMOVE,
    WM_MOUSEWHEEL,
    WM_NCCREATE,
    WM_NCDESTROY,
    WM_PAINT,
    WM_PASTE,
    WM_SETFOCUS,
    WM_SETFONT,
    WM_SETTEXT,
    WM_SIZE,
    WM_SYSKEYDOWN,
    WM_TIMER,
    WM_UNDO,
    WS_BORDER,
    WS_EX_CLIENTEDGE,
    WS_HSCROLL,
    WS_VSCROLL,
};
use rtl::window::{GWL_EXSTYLE, GWL_STYLE};

use super::change::{set_text, undo};
use super::clip::{clear, copy, cut, paste};
use super::draw::draw_edit;
use super::keys::{key, typed};
use super::messages::edit_message;
use super::mouse;
use super::text::{with_param_text, with_text};
use super::view::{invalidate, notify, place_caret, style, update_view, Measure};
use super::{
    fixed,
    kept,
    load,
    store,
    unsupported,
    State,
    DEFAULT_LIMIT,
    EM_UNDO,
    EN_KILLFOCUS,
    EN_SETFOCUS,
    ES_AUTOHSCROLL,
    ES_MULTILINE,
    ES_PASSWORD,
    FOCUSED,
    GROW,
    IN_DIALOG,
    MULTILINE,
    PASSWORD_CHAR,
    SWP_FRAME_ONLY,
};
use crate::dialog::{DLGC_HASSETSEL, DLGC_WANTALLKEYS, DLGC_WANTARROWS, DLGC_WANTCHARS};
use crate::imports::{LMEM_FIXED, LMEM_MOVEABLE, LMEM_ZEROINIT};
use crate::{caret, imports, message, paint, procedure, window};

// --- Creation and destruction --------------------------------------------------------------------

/// WM_NCCREATE: the edit's state made (its text empty, its limit the default), WS_BORDER turned
/// into WS_EX_CLIENTEDGE; what it does not serve logged. False when there was no room for it.
pub(super) fn create(window: usize) -> bool {
    let style = style(window);
    let state = imports::local_alloc(LMEM_FIXED | LMEM_ZEROINIT, core::mem::size_of::<State>());
    let text = imports::local_alloc(LMEM_MOVEABLE | LMEM_ZEROINIT, 2 * GROW);
    let starts = imports::local_alloc(LMEM_FIXED | LMEM_ZEROINIT, 4 * 8);
    let (Some(block), Some(text), Some(starts)) = (state, text, starts) else {
        for block in [state, text, starts].into_iter().flatten() {
            imports::local_free(block);
        }
        return false;
    };
    let multiline = style & ES_MULTILINE != 0;
    let s = State {
        text,
        starts,
        lines: 1,
        limit: DEFAULT_LIMIT,
        flags: if multiline { MULTILINE } else { 0 },
        password: if style & ES_PASSWORD != 0 && !multiline {
            PASSWORD_CHAR
        } else {
            0
        },
        ..State::default()
    };
    if !kept::keep(window, block) {
        for block in [block, text, starts] {
            imports::local_free(block);
        }
        return false;
    }
    store(window, &s);
    if style & WS_BORDER != 0 {
        let ex_style = window::window_data(window).map_or(0, |data| data.ex_style);
        let _ = imports::set_window_long(window, GWL_STYLE, style & !WS_BORDER, false);
        let _ = imports::set_window_long(window, GWL_EXSTYLE, ex_style | WS_EX_CLIENTEDGE, false);
        window::set_window_pos(window, 0, 0, 0, 0, 0, SWP_FRAME_ONLY);
    }
    if style & (WS_HSCROLL | WS_VSCROLL) != 0 {
        unsupported(c"user32 Edit: scroll bars (WS_HSCROLL, WS_VSCROLL) not yet implemented\n");
    }
    if multiline && style & ES_AUTOHSCROLL == 0 {
        unsupported(c"user32 Edit: a multiline edit's word wrap not yet implemented\n");
    }
    true
}

/// WM_NCDESTROY: the edit's state and its blocks freed, its record dropped first (a second
/// WM_NCDESTROY, or a step of the edit's own still running further out, finds none).
pub(super) fn destroy(window: usize) {
    let Some(block) = kept::forget(window) else {
        return;
    };
    let state = fixed::<State>(block).and_then(|held| held.as_slice().first().copied());
    if let Some(s) = state {
        for block in [s.text, s.starts, s.deleted, s.narrow] {
            if block != 0 {
                imports::local_free(block);
            }
        }
    }
    imports::local_free(block);
}

// --- The procedure -------------------------------------------------------------------------------

/// WM_GETDLGCODE: what the edit wants of the keyboard (`msg` the address of the MSG asked about,
/// 0 for none): a multiline edit wants every key but Tab and Esc, which move the dialog's focus
/// and cancel it.
fn dialog_code(s: Option<State>, msg: usize) -> u32 {
    let code = DLGC_WANTCHARS | DLGC_HASSETSEL | DLGC_WANTARROWS;
    if !s.is_some_and(|s| s.multiline()) {
        return code;
    }
    if msg != 0 {
        // SAFETY: WM_GETDLGCODE's lParam as the dialog manager hands it over: a MSG.
        let msg = unsafe { In::new(msg as *const Msg) }.read();
        if msg.message == WM_KEYDOWN && matches!(msg.wparam, VK_TAB | VK_ESCAPE) {
            return code;
        }
    }
    code | DLGC_WANTALLKEYS
}

/// WM_GETTEXT: the text into the buffer of `max` units (bytes for `ansi`), cut to leave room for
/// the terminator, terminated: the units (bytes) copied; nothing into an empty buffer.
fn get_text(window: usize, max: u32, buffer: usize, ansi: bool) -> i32 {
    let Some(s) = load(window) else {
        return 0;
    };
    if max == 0 || buffer == 0 {
        return 0;
    }
    with_text(&s, |text| {
        if ansi {
            // SAFETY: WM_GETTEXT's lParam as its sender hands it over: a buffer of wParam bytes.
            let mut out = unsafe { OutBuf::new(buffer as *mut u8, max as usize) };
            procedure::put_narrow(&mut out, text) as i32
        } else {
            // SAFETY: as above, of wParam units.
            let mut out = unsafe { OutBuf::new(buffer as *mut u16, max as usize) };
            let length = text.len().min(max as usize - 1);
            out.put(&text[..length]);
            out.set(length, 0);
            length as i32
        }
    })
    .unwrap_or(0)
}

/// The edit's procedure, for a message of the narrow (`ansi`) or wide form.
pub(super) fn edit_control(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    ansi: bool,
) -> i32 {
    let state = load(window);
    let lp = lparam as u32 as usize;
    match message {
        WM_NCCREATE => {
            if !create(window) {
                return 0;
            }
            message::default_procedure(window, message, wparam, lparam, ansi)
        }
        WM_CREATE => {
            if lp != 0 {
                // SAFETY: WM_CREATE's lParam as the window manager hands it over (or translated
                // for a narrow procedure): a CREATESTRUCT.
                let create = unsafe { In::new(lp as *const CreateStructW) }.read();
                let name = create.name as usize;
                if name >> 16 != 0 {
                    let _ = with_param_text(name, ansi, |units| {
                        if !units.is_empty() {
                            set_text(window, units);
                        }
                    });
                }
            }
            0
        }
        WM_NCDESTROY => {
            destroy(window);
            0
        }
        _ if state.is_none() => message::default_procedure(window, message, wparam, lparam, ansi),
        WM_GETDLGCODE => {
            if let Some(mut s) = state.filter(|s| lp != 0 && s.flags & IN_DIALOG == 0) {
                s.flags |= IN_DIALOG;
                store(window, &s);
            }
            (dialog_code(state, lp) | crate::combobox::edit_dialog_code(window)) as i32
        }
        WM_SETTEXT => {
            with_param_text(lp, ansi, |units| set_text(window, units)).unwrap_or(false) as i32
        }
        WM_GETTEXT => get_text(window, wparam, lp, ansi),
        WM_GETTEXTLENGTH => match state {
            Some(s) if ansi => {
                with_text(&s, |text| procedure::narrow_length(text) as i32).unwrap_or(0)
            }
            Some(s) => s.length as i32,
            None => 0,
        },
        WM_SETFONT => {
            if let Some(mut s) = state {
                s.font = wparam as usize;
                store(window, &s);
                if s.focused() {
                    focus_gained(window);
                }
                if lparam != 0 {
                    invalidate(window);
                }
            }
            0
        }
        WM_GETFONT => state.map_or(0, |s| s.font as i32),
        WM_SETFOCUS => {
            focus_gained(window);
            notify(window, EN_SETFOCUS);
            0
        }
        WM_KILLFOCUS => {
            if let Some(mut s) = state {
                s.flags &= !FOCUSED;
                store(window, &s);
            }
            caret::destroy_caret();
            invalidate(window);
            notify(window, EN_KILLFOCUS);
            0
        }
        WM_CHAR => {
            let unit = if ansi && wparam > 0x7F {
                let mut unit = [0u16; 1];
                imports::multi_byte_to_unicode(&mut unit, &[wparam as u8]);
                unit[0]
            } else {
                wparam as u16
            };
            typed(window, unit);
            1
        }
        WM_KEYDOWN => {
            // A combo box's edit hands the combo box its keys (F4, the arrows, Enter and Esc while
            // its list is down).
            if let Some(answer) = crate::combobox::edit_key(window, wparam, lparam) {
                return answer;
            }
            if key(window, wparam) {
                0
            } else {
                message::default_procedure(window, message, wparam, lparam, ansi)
            }
        }
        WM_SYSKEYDOWN if crate::combobox::edit_sys_key(window, wparam) => 0,
        WM_SIZE => {
            if state.is_some_and(|s| s.focused()) {
                update_view(window);
            } else {
                invalidate(window);
            }
            0
        }
        WM_ENABLE => {
            invalidate(window);
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            if let Some(painting) = paint::Painting::begin(window) {
                draw_edit(window, painting.dc());
            }
            0
        }
        WM_CLEAR => {
            clear(window);
            0
        }
        WM_CUT => {
            cut(window);
            0
        }
        WM_COPY => {
            copy(window);
            0
        }
        WM_PASTE => {
            paste(window);
            0
        }
        WM_UNDO | EM_UNDO => undo(window),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            mouse::press(window, wparam, lp as u32, message == WM_LBUTTONDBLCLK);
            0
        }
        WM_MOUSEMOVE => {
            mouse::drag(window, lp as u32);
            0
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            mouse::end_press(window, message == WM_LBUTTONUP);
            0
        }
        WM_TIMER if wparam == mouse::SCROLL_TIMER => {
            mouse::tick(window);
            0
        }
        WM_MOUSEWHEEL if state.is_some_and(|s| s.multiline()) && mouse::wheel(window, wparam) => 0,
        _ => match state {
            Some(s) => edit_message(window, s, message, wparam, lparam, ansi),
            None => 0,
        },
    }
}

/// The focus come to the edit: its caret made (a border's width, a line's height), placed and
/// shown, its selection redrawn.
fn focus_gained(window: usize) {
    let Some(mut s) = load(window) else {
        return;
    };
    s.flags |= FOCUSED;
    store(window, &s);
    // The text locked whatever its length, as Windows 2000's edit reads it when the focus comes
    // (the dialog2 capture's Tab to an empty edit leaves err=0 after the unfocused EM_SETSEL's 5).
    let _ = with_text(&s, |_| ());
    let height = Measure::new(window, s.font).map_or(16, |measure| measure.line_height());
    let width = crate::display::get_system_metrics(SM_CXBORDER);
    caret::create_caret(window, 0, width, height);
    place_caret(window, &mut s, true);
    store(window, &s);
    caret::show_or_hide(window, true);
    invalidate(window);
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::edit::testkit::{edit_with, locals_held, text_of};

    /// More edits than the process's old fixed table held (256): each made with its own state,
    /// then destroyed (its WM_NCDESTROY reaching the procedure after the window is gone, as for
    /// another thread's window), leaving no record and no block behind. The handles' records are
    /// made again after.
    #[test]
    fn more_edits_than_a_fixed_table_held() {
        crate::class::SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let class = wide("Edit\0");
        let make = || {
            crate::window::create_window_ex_w(
                0,
                class.as_ptr(),
                core::ptr::null(),
                0,
                0,
                0,
                40,
                14,
                0,
                0,
                0,
                0,
            )
        };
        // The first edit: the class's registration's own blocks out of the count.
        let first = make();
        assert_ne!(first, 0);
        let held = locals_held();
        let records = kept::count();
        let edits: std::vec::Vec<usize> = (0..300).map(|_| make()).collect();
        assert!(edits.iter().all(|&edit| edit != 0));
        assert_eq!(kept::count(), records + 300);
        let mut blocks: std::vec::Vec<usize> = edits
            .iter()
            .map(|&edit| kept::block(edit).unwrap())
            .collect();
        blocks.sort_unstable();
        blocks.dedup();
        assert_eq!(blocks.len(), 300, "each edit has a state of its own");
        let last = edits[299];
        assert!(set_text(last, &wide("the 301st")));
        assert_eq!(text_of(last), "the 301st");
        for &edit in &edits {
            assert_eq!(crate::window::destroy_window(edit), 1);
        }
        assert_eq!(kept::count(), records);
        assert!(edits.iter().all(|&edit| load(edit).is_none()));
        assert_eq!(locals_held(), held, "no block of the edits' is left");
        // A second round, past the old size again, from the emptied table.
        let again: std::vec::Vec<usize> = (0..300).map(|_| make()).collect();
        assert!(again.iter().all(|&edit| load(edit).is_some()));
        for &edit in &again {
            crate::window::destroy_window(edit);
        }
        crate::window::destroy_window(first);
        assert_eq!(kept::count(), 0);
    }

    /// A second WM_NCDESTROY (an edit's destruction reached twice) finds no record and frees
    /// nothing again.
    #[test]
    fn a_second_destroy_frees_nothing() {
        let window = 0x7_0090;
        let held = locals_held();
        edit_with(window, "text");
        destroy(window);
        assert_eq!(locals_held(), held);
        destroy(window);
        assert_eq!(locals_held(), held);
        assert!(load(window).is_none());
    }
}
