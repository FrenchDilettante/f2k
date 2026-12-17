//! The default window procedure, DefWindowProc ([`default_procedure`]).
//!
//! DefWindowProc keeps the window's text with the window manager, as Windows 2000's does: its
//! WM_NCCREATE sets the title the creation names, its WM_SETTEXT sets the text, and its WM_GETTEXT
//! and WM_GETTEXTLENGTH read it, through NtUserDefSetText and NtUserQueryWindow, in the form of the
//! DefWindowProc called. The records it keeps of each window (the UI state, the icons) are
//! [`crate::defrecords`]'.

use core::sync::atomic::{AtomicU32, Ordering};

use rtl::display::{COLOR_3DFACE, COLOR_SCROLLBAR, COLOR_WINDOW, COLOR_WINDOWTEXT};
use rtl::edge::{In, InStr, OutBuf};
use rtl::nonclient::HTMENU;
use rtl::user::*;
use rtl::window::{SWP_NOCLIENTMOVE, SWP_NOCLIENTSIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOWMAXIMIZED};

use crate::defrecords::*;
use crate::message::send;
use crate::procedure;
use crate::{
    focus,
    imports,
    menubar,
    menukeys,
    menuloop,
    menumouse,
    mouse,
    movesize,
    ncmouse,
    nonclient,
    paint,
    sysmenu,
    window,
};

/// The default window procedure's answer to a message of the narrow (`ansi`) or wide form:
/// WM_NCCREATE the title the CREATESTRUCT names set, TRUE (the creation goes on); WM_SETTEXT the
/// text set (the caption redrawn), TRUE; WM_GETTEXT the text copied into the buffer (as much as
/// fits with its terminator; nothing into an empty one), the units or bytes copied;
/// WM_GETTEXTLENGTH the text's length; WM_CLOSE the window destroyed; WM_PAINT the window validated
/// through BeginPaint and EndPaint; WM_ACTIVATE the focus to a window being activated that is not
/// minimized, as the documentation gives it; WM_ERASEBKGND the client area filled with the class's
/// background brush (GCL_HBRBACKGROUND: a brush, or a system color's index plus one), TRUE, or
/// FALSE for a class with none; WM_CTLCOLOR* a control's colors set in its DC and the brush it
/// paints its background with answered (the window colors for an edit control and a list box, the
/// scroll bar's color for a scroll bar, the 3D face for the others, the text in COLOR_WINDOWTEXT);
/// WM_QUERYENDSESSION TRUE (the session may end, as the message's documentation gives
/// DefWindowProc's answer), whatever its lParam; the non-client messages ([`nonclient`]):
/// WM_NCCALCSIZE the frame taken off the rectangle, WM_NCHITTEST the part under the point,
/// WM_NCPAINT the frame drawn, WM_NCACTIVATE the caption redrawn, TRUE; the system keys (Alt or
/// F10 alone, and Alt with a character, send the top-level window SC_KEYMENU, Alt+F4 SC_CLOSE)
/// and WM_SYSCOMMAND ([`system_command`]); the non-client mouse ([`ncmouse`]: WM_NCLBUTTONDOWN's
/// system commands and caption buttons, WM_NCLBUTTONDBLCLK's, WM_NCRBUTTONDOWN's WM_CONTEXTMENU);
/// WM_CANCELMODE the window's menu loop ended ([`menuloop::cancel_mode`]) and its capture released;
/// WM_SETCURSOR the cursor set, WM_MOUSEACTIVATE MA_ACTIVATE, WM_MOUSEWHEEL a child's handed to its
/// parent ([`mouse`]); WM_SETREDRAW the window's
/// WS_VISIBLE set or cleared, 0; WM_CONTEXTMENU a child's handed to its parent, a top-level
/// window's system menu opened on its caption, 0; WM_SETICON the
/// window's big or small icon kept, the one it replaces answered, the caption redrawn, and
/// WM_GETICON's answer it ([`set_icon`]); WM_WINDOWPOSCHANGING a resize's size clamped into the
/// window's tracking sizes by win32k, which sends WM_GETMINMAXINFO for them (WM_GETMINMAXINFO
/// itself leaves the window manager's defaults as they are); 0 to everything else,
/// WM_ENDSESSION included, and to a text message for a handle naming no window.
/// The messages Windows 2000's acts on and F2K's does not yet ([`UNHANDLED_MESSAGES`]) are logged,
/// each once per process.
pub fn default_procedure(window: usize, message: u32, wparam: u32, lparam: i32, ansi: bool) -> i32 {
    match message {
        WM_NCCREATE => {
            if lparam != 0 {
                // SAFETY: WM_NCCREATE's lParam as the window manager hands it over (or translated
                // for a narrow procedure): a CREATESTRUCT.
                let create = unsafe { In::new(lparam as usize as *const CreateStructW) }.read();
                // A resource id in the name's place (its high word zero) is no text.
                let name = if create.name >> 16 == 0 {
                    0
                } else {
                    create.name
                };
                let _ = set_text(window, name as i32, ansi);
            }
            1
        }
        WM_SETTEXT => {
            let set = set_text(window, lparam, ansi);
            if set {
                nonclient::redraw_caption(window);
            }
            set as i32
        }
        WM_GETTEXT => get_text(window, wparam, lparam, ansi) as i32,
        WM_GETTEXTLENGTH => text_length(window, ansi) as i32,
        WM_ERASEBKGND => erase_background(window, wparam as usize) as i32,
        WM_CTLCOLORMSGBOX..=WM_CTLCOLORSTATIC => control_colors(wparam as usize, message) as i32,
        WM_QUERYENDSESSION => 1,
        WM_CHANGEUISTATE => {
            change_ui_state(window, wparam);
            0
        }
        WM_UPDATEUISTATE => {
            update_ui_state(window, wparam);
            0
        }
        WM_QUERYUISTATE => ui_state(window) as i32,
        WM_NCDESTROY => {
            forget_ui_state(window);
            forget_icons(window);
            0
        }
        WM_SETREDRAW => {
            let _ = imports::call_hwnd_param_lock(window, wparam, HWND_PARAM_LOCK_SET_REDRAW);
            0
        }
        WM_CONTEXTMENU => {
            context_menu(window, wparam, lparam);
            0
        }
        WM_SETICON => {
            let previous = set_icon(window, wparam, lparam as u32);
            // The caption shows the small icon: redrawn, as Windows 2000's DefWindowProc does.
            let error = imports::last_error();
            crate::nonclient::redraw_caption(window);
            imports::set_last_error(error);
            previous as i32
        }
        WM_GETICON => icon_of(window, wparam) as i32,
        WM_WINDOWPOSCHANGED => {
            window_pos_changed(window, lparam);
            0
        }
        WM_WINDOWPOSCHANGING => {
            // The kernel's half (Windows 2000's xxxHandleWindowPosChanging): a resize clamped into
            // the window's tracking sizes, WM_GETMINMAXINFO sent to it meanwhile.
            if lparam != 0 {
                let _ = imports::call_hwnd_param_lock(
                    window,
                    lparam as u32,
                    HWND_PARAM_LOCK_WINDOW_POS_CHANGING,
                );
            }
            0
        }
        WM_NCCALCSIZE => nonclient::calc_size(window, wparam, lparam),
        WM_NCHITTEST => nonclient::hit_test(window, lparam),
        WM_NCPAINT => nonclient::paint(window),
        WM_NCACTIVATE => nonclient::activate(window, wparam),
        WM_NCLBUTTONDOWN => {
            ncmouse::left_down(window, wparam, lparam);
            0
        }
        WM_NCLBUTTONDBLCLK => {
            ncmouse::left_double(window, wparam, lparam);
            0
        }
        WM_NCRBUTTONDOWN => {
            ncmouse::right_down(window, wparam);
            0
        }
        WM_SYSKEYDOWN | WM_SYSKEYUP | WM_KEYDOWN | WM_KEYUP | WM_SYSCHAR => {
            system_key(window, message, wparam, lparam);
            0
        }
        WM_SYSCOMMAND => {
            system_command(window, wparam, lparam, ansi);
            0
        }
        WM_CANCELMODE => {
            menuloop::cancel_mode(window);
            mouse::cancel_capture(window);
            0
        }
        WM_SETCURSOR => mouse::set_cursor_default(window, wparam, lparam),
        WM_MOUSEACTIVATE => mouse::mouse_activate_default(window, wparam, lparam),
        WM_MOUSEWHEEL => mouse::mouse_wheel_default(window, wparam, lparam),
        WM_ACTIVATE => {
            if wparam & 0xFFFF != WA_INACTIVE && wparam >> 16 == 0 {
                focus::activate_focus(window);
            }
            0
        }
        WM_CLOSE => {
            window::destroy_window(window);
            0
        }
        WM_PAINT => {
            paint::validate_by_painting(window);
            0
        }
        _ => {
            if let Some(&(_, what)) = UNHANDLED_MESSAGES.iter().find(|&&(m, _)| m == message) {
                crate::stub::message_once(
                    &DEFAULT_LOGGED,
                    message,
                    default_entry(ansi),
                    format_args!("{what} is not yet implemented"),
                    (window, message, wparam, lparam),
                );
            }
            0
        }
    }
}

/// DefWindowProc's WM_WINDOWPOSCHANGED: WM_MOVE (the client area's origin in the parent's client
/// coordinates, the screen's for a top-level window) unless the client area kept its place, then
/// WM_SIZE (SIZE_MINIMIZED, SIZE_MAXIMIZED or SIZE_RESTORED, and the client area's size) unless it
/// kept its size, both sent to `window`, as guigeo `sizemsg` captured (a procedure keeping the
/// message from DefWindowProc gets neither).
fn window_pos_changed(window: usize, lparam: i32) {
    if lparam == 0 {
        return;
    }
    // SAFETY: WM_WINDOWPOSCHANGED's lParam: a WINDOWPOS.
    let pos = unsafe { In::new(lparam as usize as *const rtl::window::WindowPos) }.read();
    let Ok(info) = window::window_info(window) else {
        return;
    };
    let client = info.client;
    if pos.flags & SWP_NOCLIENTMOVE == 0 {
        let parent = window::links(window).map_or(0, |l| l.parent as usize);
        let (dx, dy) =
            window::window_info(parent).map_or((0, 0), |p| (p.client.left, p.client.top));
        let (x, y) = (client.left - dx, client.top - dy);
        let at = ((y as u16 as u32) << 16) | x as u16 as u32;
        send(window, WM_MOVE, 0, at as i32);
    }
    if pos.flags & SWP_NOCLIENTSIZE == 0 {
        let command = if info.style & WS_MINIMIZE != 0 {
            1
        } else if info.style & 0x0100_0000 != 0 {
            2
        } else {
            0
        };
        let (cx, cy) = (client.right - client.left, client.bottom - client.top);
        let size = ((cy as u16 as u32) << 16) | cx as u16 as u32;
        send(window, WM_SIZE, command, size as i32);
    }
}

/// The messages DefWindowProc acts on in Windows 2000 that F2K's does not yet (it answers 0), and
/// what Windows 2000's does with each.
const UNHANDLED_MESSAGES: [(u32, &str); 6] = [
    (
        0x0013,
        "WM_QUERYOPEN (TRUE: the minimized window may be restored)",
    ),
    (0x0037, "WM_QUERYDRAGICON (the class's icon)"),
    (0x0317, "WM_PRINT (the window drawn into the DC)"),
    (0x0032, "WM_SETHOTKEY (the window's activation hot key)"),
    (0x0033, "WM_GETHOTKEY (the window's activation hot key)"),
    (
        0x0055,
        "WM_NOTIFYFORMAT (the window's form answered: NFR_ANSI or NFR_UNICODE)",
    ),
];

/// DefWindowProc's WM_CONTEXTMENU: a child hands it to its parent, as it came, its answer
/// dropped (guimsg `ctxmenu`: the parent's procedure answers 5, the child's send 0); a top-level
/// window's opens its system menu at the point when the point is on its caption
/// ([`sysmenu::context_menu`]).
fn context_menu(window: usize, wparam: u32, lparam: i32) {
    if window::style_of(window).unwrap_or(0) & WS_CHILD == 0 {
        sysmenu::context_menu(window, lparam);
        return;
    }
    if let Ok(links) = window::links(window) {
        if links.parent != 0 {
            let _ = send(links.parent as usize, WM_CONTEXTMENU, wparam, lparam);
        }
    }
}

/// The default procedure's cases logged in this process: a message, a system command, a key.
static DEFAULT_LOGGED: rtl::stub::Logged<32> = rtl::stub::Logged::new();

/// DefWindowProc's entry in the caller's form, as its lines name it.
fn default_entry(ansi: bool) -> &'static rtl::stub::Entry {
    if ansi {
        &crate::spec::DefWindowProcA
    } else {
        &crate::spec::DefWindowProcW
    }
}

/// DefWindowProc's WM_ERASEBKGND: the client area of `window` filled through `dc` with its class's
/// background brush; whether there was one to fill with. A null `dc` — win32k's synchronous
/// WM_ERASEBKGND (a position change's) hands no DC — takes the window's own DC for the fill, as
/// the GetUpdateRect erase path does.
fn erase_background(window: usize, dc: usize) -> bool {
    let own = dc == 0;
    let dc = if own {
        match imports::get_dc(window) {
            Ok(dc) => dc as usize,
            Err(_) => return false,
        }
    } else {
        dc
    };
    let answer = (|| {
        let Some(class) = window::class_data(window) else {
            return false;
        };
        if class.background == 0 {
            return false;
        }
        let Some(client) = window::client_rect(window) else {
            return false;
        };
        crate::draw::fill(dc, client, class.background as usize)
    })();
    if own {
        let _ = imports::delete_dc(dc);
    }
    answer
}

/// DefWindowProc's WM_CTLCOLOR*: the text color COLOR_WINDOWTEXT and the background color of the
/// control's kind set in its DC `dc`, the brush of that color answered.
fn control_colors(dc: usize, message: u32) -> usize {
    let background = match message {
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => COLOR_WINDOW,
        WM_CTLCOLORSCROLLBAR => COLOR_SCROLLBAR,
        _ => COLOR_3DFACE,
    };
    imports::set_text_color(dc, crate::display::get_sys_color(COLOR_WINDOWTEXT as i32));
    imports::set_bk_color(dc, crate::display::get_sys_color(background as i32));
    crate::display::get_sys_color_brush(background as i32)
}

/// The menu key pressed with no other key since (VK_MENU or VK_F10), 0 for none: the default
/// procedure's WM_SYSKEYUP of that key opens the menu. Windows 2000 keeps this in win32k's input
/// state; F2K's default procedure keeps it per process, from the key messages it is handed.
static MENU_KEY_ALONE: AtomicU32 = AtomicU32::new(0);

/// A key message's lParam bits: Alt down (the context code), the key down before (a repeat).
const KEY_CONTEXT: i32 = 1 << 29;
const KEY_PREVIOUS: i32 = 1 << 30;

/// The top-level window `window` is in: itself, or its first ancestor that is not a child.
fn top_level(window: usize) -> usize {
    let mut at = window;
    while window::style_of(at).is_some_and(|style| style & WS_CHILD != 0) {
        match window::links(at) {
            Ok(links) if links.parent != 0 => at = links.parent as usize,
            _ => break,
        }
    }
    at
}

/// The default procedure's system keys: Alt or F10 pressed and released alone sends the top-level
/// window WM_SYSCOMMAND SC_KEYMENU (lParam 0), Alt with a character SC_KEYMENU with the character
/// (a space, Alt+Space, opens the system menu), Alt+F4 SC_CLOSE.
fn system_key(window: usize, message: u32, wparam: u32, lparam: i32) {
    let send_command = |command: u32, parameter: i32| {
        let _ = send(top_level(window), WM_SYSCOMMAND, command, parameter);
    };
    match message {
        WM_SYSKEYDOWN if wparam == VK_MENU || wparam == VK_F10 => {
            if lparam & KEY_PREVIOUS == 0 {
                MENU_KEY_ALONE.store(wparam, Ordering::Relaxed);
                if wparam == VK_MENU {
                    menubar::alt_held(top_level(window), true);
                }
            }
        }
        WM_SYSKEYDOWN => {
            MENU_KEY_ALONE.store(0, Ordering::Relaxed);
            if wparam == VK_F4 && lparam & KEY_CONTEXT != 0 {
                send_command(SC_CLOSE, 0);
            }
        }
        WM_SYSKEYUP | WM_KEYUP if wparam == VK_MENU => {
            menubar::alt_held(top_level(window), false);
            let alone = MENU_KEY_ALONE.swap(0, Ordering::Relaxed) == wparam;
            if message == WM_SYSKEYUP && alone {
                send_command(SC_KEYMENU, 0);
            }
        }
        WM_SYSKEYUP if wparam == VK_F10 => {
            if MENU_KEY_ALONE.swap(0, Ordering::Relaxed) == wparam {
                send_command(SC_KEYMENU, 0);
            }
        }
        WM_SYSCHAR => {
            MENU_KEY_ALONE.store(0, Ordering::Relaxed);
            if lparam & KEY_CONTEXT != 0 {
                send_command(SC_KEYMENU, wparam as i32);
            }
        }
        WM_KEYDOWN => MENU_KEY_ALONE.store(0, Ordering::Relaxed),
        _ => {}
    }
}

/// The default procedure's WM_SYSCOMMAND: SC_KEYMENU runs the window's keyboard menu loop
/// ([`menukeys::track_keyboard`]), with a space the system menu's ([`sysmenu::track_keyboard`]);
/// SC_MOUSEMENU on HTMENU its loop from a press on the bar ([`menumouse::track_mouse`]), on
/// HTSYSMENU the system menu's ([`sysmenu::track_mouse`]); SC_MOVE and SC_SIZE the move and size
/// loop ([`movesize::move_size`]); SC_CLOSE sends WM_CLOSE; SC_MINIMIZE, SC_MAXIMIZE and SC_RESTORE
/// show the window SW_MINIMIZE, SW_SHOWMAXIMIZED and SW_RESTORE, as Windows 2000's xxxSysCommand
/// does (guimsg `syscmd`: one WM_SIZE each, SIZE_MINIMIZED, SIZE_MAXIMIZED, SIZE_RESTORED); the
/// other system commands are not served yet, and logged (an application's own commands, below
/// 0xF000, are not the default procedure's).
fn system_command(window: usize, wparam: u32, lparam: i32, ansi: bool) {
    match wparam & 0xFFF0 {
        SC_KEYMENU if lparam == VK_SPACE as i32 => sysmenu::track_keyboard(window),
        SC_KEYMENU => menukeys::track_keyboard(window, lparam as u32),
        command if command == menumouse::SC_MOUSEMENU && wparam & 0xF == HTMENU => {
            menumouse::track_mouse(window, lparam);
        }
        _ if sysmenu::is_box_press(wparam) => sysmenu::track_mouse(window),
        SC_MOVE | SC_SIZE => movesize::move_size(window, wparam, lparam),
        SC_CLOSE => {
            let _ = send(window, WM_CLOSE, 0, 0);
        }
        SC_MINIMIZE => {
            window::show_window(window, SW_MINIMIZE);
        }
        SC_MAXIMIZE => {
            window::show_window(window, SW_SHOWMAXIMIZED);
        }
        SC_RESTORE => {
            window::show_window(window, SW_RESTORE);
        }
        command if command >= 0xF000 => {
            let name = SYSTEM_COMMANDS
                .iter()
                .find(|&&(c, _)| c == command)
                .map_or("this system command", |&(_, name)| name);
            crate::stub::message_once(
                &DEFAULT_LOGGED,
                command,
                default_entry(ansi),
                format_args!("{name} is not yet implemented"),
                (window, WM_SYSCOMMAND, wparam, lparam),
            );
        }
        _ => {}
    }
}

/// The system commands (winuser.h's SC_*) by name, as a log line names them.
const SYSTEM_COMMANDS: [(u32, &str); 16] = [
    (0xF000, "SC_SIZE"),
    (0xF010, "SC_MOVE"),
    (0xF020, "SC_MINIMIZE"),
    (0xF030, "SC_MAXIMIZE"),
    (0xF040, "SC_NEXTWINDOW"),
    (0xF050, "SC_PREVWINDOW"),
    (0xF070, "SC_VSCROLL"),
    (0xF080, "SC_HSCROLL"),
    (0xF090, "SC_MOUSEMENU"),
    (0xF110, "SC_ARRANGE"),
    (0xF120, "SC_RESTORE"),
    (0xF130, "SC_TASKLIST"),
    (0xF140, "SC_SCREENSAVE"),
    (0xF150, "SC_HOTKEY"),
    (0xF170, "SC_MONITORPOWER"),
    (0xF180, "SC_CONTEXTHELP"),
];
/// DefWindowProc's WM_SETTEXT: the window's text set to the string at `text` (the narrow form's
/// when `ansi`; 0: the empty text). Whether it was.
fn set_text(window: usize, text: i32, ansi: bool) -> bool {
    if !ansi || text == 0 {
        return imports::def_set_text(window, text as usize).is_ok();
    }
    // SAFETY: WM_SETTEXT's lParam (or a narrow CREATESTRUCT's name) as its sender hands it over: a
    // NUL-terminated string, narrow in this form.
    let text = unsafe { InStr::new(text as usize as *const u8) };
    crate::with_wide_z(text.bytes(), |units| {
        imports::def_set_text(window, units.as_ptr() as usize).is_ok()
    })
    .unwrap_or(false)
}

/// The units of a window's text kept in the copy itself; a longer text is copied into a block of
/// the process heap.
const TEXT_UNITS: usize = 256;

/// A copy of a window's text, as long as it is ([`window_text`]).
pub struct WindowText {
    /// The answer's head (the length, two units), then the text when it fits.
    short: [u16; 2 + TEXT_UNITS],
    /// The answer, as `short`, for a longer text.
    long: Option<imports::HeapBlock>,
    length: usize,
}

impl Default for WindowText {
    fn default() -> Self {
        WindowText {
            short: [0; 2 + TEXT_UNITS],
            long: None,
            length: 0,
        }
    }
}

impl WindowText {
    /// The text's units.
    pub fn as_slice(&self) -> &[u16] {
        let answer = match &self.long {
            Some(block) => block.units(),
            None => &self.short[..],
        };
        &answer[2..2 + self.length]
    }
}

/// The window's text, as the window manager holds it, whole: none for a handle naming no window.
/// A text longer than the copy's own room is asked for again into a block of the process heap
/// (again while it grows meanwhile); with no room on the heap, the copy holds what fits.
pub fn window_text(window: usize) -> Option<WindowText> {
    let mut text = WindowText::default();
    let mut length = imports::query_window_text(window, &mut text.short).ok()?;
    text.length = length.min(TEXT_UNITS);
    while length > text.length {
        let Some(mut block) = imports::HeapBlock::new(2 * (2 + length)) else {
            return Some(text);
        };
        let room = length;
        length = imports::query_window_text(window, block.units_mut()).ok()?;
        text.long = Some(block);
        text.length = length.min(room);
    }
    Some(text)
}

/// DefWindowProc's WM_GETTEXT: the window's text copied into the buffer of `max` units (bytes in
/// the narrow form) at `buffer`, cut to leave room for the terminator, terminated: the units (or
/// bytes) copied before it. An empty buffer is left as it is.
fn get_text(window: usize, max: u32, buffer: i32, ansi: bool) -> usize {
    if max == 0 || buffer == 0 {
        return 0;
    }
    let Some(text) = window_text(window) else {
        return 0;
    };
    let text = text.as_slice();
    if ansi {
        // SAFETY: WM_GETTEXT's lParam as its sender hands it over: a buffer of wParam bytes.
        let mut out = unsafe { OutBuf::new(buffer as usize as *mut u8, max as usize) };
        procedure::put_narrow(&mut out, text)
    } else {
        // SAFETY: WM_GETTEXT's lParam as its sender hands it over: a buffer of wParam units.
        let mut out = unsafe { OutBuf::new(buffer as usize as *mut u16, max as usize) };
        let length = text.len().min(max as usize - 1);
        out.put(&text[..length]);
        out.set(length, 0);
        length
    }
}

/// DefWindowProc's WM_GETTEXTLENGTH: the window's text's length in units (in bytes, the narrow
/// form's, when `ansi`).
fn text_length(window: usize, ansi: bool) -> usize {
    match window_text(window) {
        Some(text) if ansi => procedure::narrow_length(text.as_slice()),
        Some(text) => text.as_slice().len(),
        None => 0,
    }
}

/// DefWindowProcA: the default window procedure's answer to a narrow message.
#[unsafe(export_name = "f2k_export_DefWindowProcA")]
pub extern "system" fn def_window_proc_a(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    default_procedure(window, message, wparam, lparam, true)
}

/// DefWindowProcW: the default window procedure's answer to a wide message.
#[unsafe(export_name = "f2k_export_DefWindowProcW")]
pub extern "system" fn def_window_proc_w(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    default_procedure(window, message, wparam, lparam, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::wm;
    use crate::message::tests::*;
    use crate::window::{create_window_ex_a, is_window};

    /// A window's text is kept whole however long it is: 10,000 units set through the default
    /// procedure's service come back whole, their length in both forms (code page 1252's narrow
    /// form a byte each, U+4E00's its default character), and InternalGetWindowText cuts them to
    /// its buffer only.
    ///
    /// Pins: user32.InternalGetWindowText
    #[test]
    fn a_long_text_is_kept_whole() {
        let window = window();
        let text: std::vec::Vec<u16> = (0..10_000u32)
            .map(|i| match i % 3 {
                0 => 0x41 + (i % 26) as u16,
                1 => 0xE9,
                _ => 0x4E00,
            })
            .chain([0])
            .collect();
        assert!(imports::def_set_text(window, text.as_ptr() as usize).is_ok());
        let held = window_text(window).unwrap();
        assert_eq!(held.as_slice(), &text[..10_000]);
        assert_eq!(text_length(window, false), 10_000);
        assert_eq!(text_length(window, true), 10_000);
        let mut buffer = std::vec![0x23u16; 10_002];
        // SAFETY: the test's own buffer, of the counts given.
        let copied =
            unsafe { crate::window::internal_get_window_text(window, buffer.as_mut_ptr(), 10_002) };
        assert_eq!(copied, 10_000);
        assert_eq!(&buffer[..10_001], &text[..]);
        // SAFETY: as above.
        let copied =
            unsafe { crate::window::internal_get_window_text(window, buffer.as_mut_ptr(), 300) };
        assert_eq!((copied, buffer[299]), (299, 0));
        assert_eq!(&buffer[..299], &text[..299]);
    }

    /// DefWindowProc: WM_CLOSE destroys the window (its procedure sees the destruction), WM_NULL
    /// and the rest answer 0, WM_ENDSESSION among them, WM_ERASEBKGND for a window there is none
    /// of; WM_NCCREATE and WM_QUERYENDSESSION TRUE, a logoff's WM_QUERYENDSESSION too.
    ///
    /// Pins: user32.DefWindowProcA, user32.DefWindowProcW
    #[test]
    fn the_default_procedure() {
        let window = window();
        assert_eq!(def_window_proc_a(window, WM_CLOSE, 0, 0), 0);
        let messages: std::vec::Vec<u32> = seen().iter().map(|seen| seen.1).collect();
        assert_eq!(messages, [WM_DESTROY, WM_NCDESTROY]);
        assert_eq!(is_window(window), 0);
        assert_eq!(def_window_proc_w(window, WM_NULL, 0, 0), 0);
        assert_eq!(def_window_proc_w(window, WM_NCCREATE, 0, 0), 1);
        assert_eq!(def_window_proc_w(window, WM_ERASEBKGND, 0, 0), 0);
        assert_eq!(def_window_proc_a(window, WM_QUERYENDSESSION, 0, 0), 1);
        let logoff = ENDSESSION_LOGOFF as i32;
        assert_eq!(def_window_proc_w(window, WM_QUERYENDSESSION, 0, logoff), 1);
        assert_eq!(def_window_proc_a(window, WM_ENDSESSION, 1, 0), 0);
        assert_eq!(def_window_proc_w(window, WM_ENDSESSION, 0, logoff), 0);
        assert!(seen().is_empty());
    }

    /// guimsg `redraw`: WM_SETREDRAW FALSE clears the window's WS_VISIBLE, TRUE sets it again,
    /// both answering 0.
    ///
    /// Pins: user32.DefWindowProcW
    #[test]
    fn set_redraw_turns_the_visibility_off_and_on() {
        let window = window();
        crate::window::show_window(window, 5);
        let visible = || crate::window::style_of(window).unwrap() & 0x1000_0000 != 0;
        assert!(visible());
        assert_eq!(def_window_proc_w(window, WM_SETREDRAW, 0, 0), 0);
        assert!(!visible());
        assert_eq!(def_window_proc_w(window, WM_SETREDRAW, 1, 0), 0);
        assert!(visible());
    }

    /// guimsg `ctxmenu`: a child's WM_CONTEXTMENU reaches its parent's procedure as it came, and
    /// the child's DefWindowProc answers 0; a top-level window's goes nowhere.
    ///
    /// Pins: user32.DefWindowProcW
    #[test]
    fn a_childs_context_menu_goes_to_its_parent() {
        let parent = window();
        // SAFETY: the tests' own class name, registered by window().
        let child = unsafe {
            create_window_ex_a(
                0,
                c"F2KGuimsg".as_ptr().cast(),
                c"child".as_ptr().cast(),
                0x4000_0000,
                10,
                10,
                50,
                30,
                parent,
                0,
                0,
                0,
            )
        };
        assert_ne!(child, 0);
        seen();
        assert_eq!(
            def_window_proc_w(child, WM_CONTEXTMENU, child as u32, 0x0014_000A),
            0
        );
        assert_eq!(
            seen(),
            [(parent as u32, WM_CONTEXTMENU, child as u32, 0x0014_000A)]
        );
        assert_eq!(
            def_window_proc_w(parent, WM_CONTEXTMENU, parent as u32, 0),
            0
        );
        assert!(seen().is_empty());
    }

    /// DefWindowProc's WM_ERASEBKGND fills the client area with the class's background (a system
    /// color's index plus one), TRUE; a class with none is left, FALSE. WM_CTLCOLORBTN answers the
    /// 3D face's brush.
    ///
    /// Pins: user32.DefWindowProcW
    #[test]
    fn the_background_is_the_classs() {
        use crate::imports::host::canvas::{canvas, CANVAS_DC, PAPER};
        let window = window();
        assert_eq!(
            def_window_proc_w(window, WM_ERASEBKGND, CANVAS_DC as u32, 0),
            0
        );
        assert_eq!(canvas(|canvas| canvas.pixels[0]), PAPER);
        wm(|wm| {
            let atom = wm
                .windows
                .iter()
                .find(|w| w.handle as usize == window)
                .unwrap()
                .atom;
            wm.classes
                .iter_mut()
                .find(|c| c.atom == atom)
                .unwrap()
                .class
                .background = 6;
        });
        assert_eq!(
            def_window_proc_w(window, WM_ERASEBKGND, CANVAS_DC as u32, 0),
            1
        );
        assert_eq!(canvas(|canvas| canvas.pixels[0]), 0x00FF_FFFF);
        assert_eq!(
            def_window_proc_w(window, WM_CTLCOLORBTN, CANVAS_DC as u32, 0) as u32,
            rtl::gdi::sys_color_brush(15).unwrap()
        );
    }

    /// DefWindowProc's WM_ERASEBKGND with no DC — win32k's synchronous one hands none — takes the
    /// window's own DC for the fill: the client area is filled with the class's background, TRUE.
    ///
    /// Pins: user32.DefWindowProcW
    #[test]
    fn the_erase_without_a_dc_takes_the_windows_own() {
        use crate::imports::host::canvas::{canvas, CANVAS_DC, PAPER};
        let window = window();
        wm(|wm| {
            let atom = wm
                .windows
                .iter()
                .find(|w| w.handle as usize == window)
                .unwrap()
                .atom;
            wm.classes
                .iter_mut()
                .find(|c| c.atom == atom)
                .unwrap()
                .class
                .background = 6;
        });
        assert_eq!(canvas(|canvas| canvas.pixels[0]), PAPER);
        // The next GetDC hands out the canvas's DC, so the fill lands on it.
        crate::imports::host::get_dc_override(CANVAS_DC as u32);
        assert_eq!(def_window_proc_w(window, WM_ERASEBKGND, 0, 0), 1);
        assert_eq!(canvas(|canvas| canvas.pixels[0]), 0x00FF_FFFF);
    }
}
