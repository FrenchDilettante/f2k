//! The default window procedure's non-client mouse messages, as Windows 2000's xxxDWP_NCMouse
//! and xxxTrackCaptionButton serve them:
//!
//! - WM_NCLBUTTONDOWN turns the hit-test code into a system command sent to the window, the press's
//!   screen point in lParam ([`press_command`]): the caption SC_MOVE | HTCAPTION (0xF012), a sizing
//!   border SC_SIZE plus its WMSZ_* edge (0xF001 to 0xF008), the system menu's box SC_MOUSEMENU |
//!   HTSYSMENU (0xF093), the menu bar SC_MOUSEMENU | HTMENU (0xF095).
//! - A press on a caption button is tracked first ([`track_button`]): the window takes the capture,
//!   the button is drawn pushed while the pointer is over it and raised while it is not; the
//!   release over it sends its command ([`button_command`]: SC_CLOSE, SC_MINIMIZE or SC_MAXIMIZE,
//!   SC_RESTORE for the button of the state the window is in, SC_CONTEXTHELP), the press's point in
//!   lParam, after the capture is released; a release elsewhere does nothing. A disabled button
//!   takes no press.
//! - WM_NCLBUTTONDBLCLK ([`double_command`]): on the caption, SC_RESTORE for a minimized or
//!   maximized window, else SC_MAXIMIZE when it has a maximize box; on the system menu's box,
//!   SC_CLOSE.
//! - WM_NCRBUTTONDOWN on the caption or its buttons: the window takes the capture until the right
//!   button's release, then WM_CONTEXTMENU (the window, the release's screen point) when the
//!   release is on the caption too; the default procedure's WM_CONTEXTMENU then opens the system
//!   menu there ([`crate::sysmenu`]).
//!
//! Every loop here dispatches the messages it does not take (the window's paints, its timers) and
//! ends, doing nothing, when the window loses the capture.

use rtl::gdi::Point;
use rtl::nonclient::{
    Caption,
    HTBOTTOMRIGHT,
    HTCAPTION,
    HTCLOSE,
    HTHELP,
    HTLEFT,
    HTMAXBUTTON,
    HTMENU,
    HTMINBUTTON,
    HTSYSMENU,
};
use rtl::user::{
    Msg,
    SC_CLOSE,
    SC_CONTEXTHELP,
    SC_MAXIMIZE,
    SC_MINIMIZE,
    SC_MOVE,
    SC_RESTORE,
    SC_SIZE,
    WM_CONTEXTMENU,
    WM_LBUTTONUP,
    WM_MOUSEMOVE,
    WM_RBUTTONUP,
    WM_SYSCOMMAND,
    WS_CHILD,
    WS_MAXIMIZE,
    WS_MAXIMIZEBOX,
    WS_MINIMIZE,
    WS_SYSMENU,
};

use crate::menumouse::{is_mouse, SC_MOUSEMENU};
use crate::nonclient::{self, Framed};
use crate::{message, mouse, movesize};

/// The system command a press on the hit-test code `hit` sends at once; none for a caption button
/// (tracked first) or a part a press does nothing on.
pub fn press_command(hit: u32) -> Option<u32> {
    match hit {
        HTCAPTION => Some(SC_MOVE | HTCAPTION),
        HTLEFT..=HTBOTTOMRIGHT => Some(SC_SIZE + movesize::wmsz(hit)),
        HTSYSMENU | HTMENU => Some(SC_MOUSEMENU | hit),
        _ => None,
    }
}

/// The command of the caption button `hit` of a window of `style`, which its release over it
/// sends; none for a code that is no caption button.
pub fn button_command(hit: u32, style: u32) -> Option<u32> {
    match hit {
        HTCLOSE => Some(SC_CLOSE),
        HTMINBUTTON if style & WS_MINIMIZE != 0 => Some(SC_RESTORE),
        HTMINBUTTON => Some(SC_MINIMIZE),
        HTMAXBUTTON if style & WS_MAXIMIZE != 0 => Some(SC_RESTORE),
        HTMAXBUTTON => Some(SC_MAXIMIZE),
        HTHELP => Some(SC_CONTEXTHELP),
        _ => None,
    }
}

/// The command a double-click on `hit` sends a window of `style`; none for another part.
pub fn double_command(hit: u32, style: u32) -> Option<u32> {
    match hit {
        HTCAPTION if style & (WS_MINIMIZE | WS_MAXIMIZE) != 0 => Some(SC_RESTORE),
        HTCAPTION if style & WS_MAXIMIZEBOX != 0 => Some(SC_MAXIMIZE),
        HTSYSMENU if style & WS_SYSMENU != 0 => Some(SC_CLOSE),
        _ => None,
    }
}

/// A press on a caption button, tracked: whether the button is drawn pushed (the pointer over it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonPress {
    pub hit: u32,
    pub pushed: bool,
}

impl ButtonPress {
    /// The press on the button `hit`: pushed.
    pub fn new(hit: u32) -> Self {
        ButtonPress { hit, pushed: true }
    }

    /// The pointer moved onto the part `now`: the button's new look when it changes (pushed over
    /// the button, raised off it).
    pub fn moved(&mut self, now: u32) -> Option<bool> {
        let over = now == self.hit;
        (over != self.pushed).then(|| {
            self.pushed = over;
            over
        })
    }

    /// The release on the part `now`: whether the button acts (released over it).
    pub fn acts(&self, now: u32) -> bool {
        now == self.hit
    }
}

/// The part of `window` at the screen point `pt`, as the default WM_NCHITTEST answers it.
fn part_at(window: usize, pt: Point) -> u32 {
    let lparam = (pt.x as u16 as u32 | (pt.y as u16 as u32) << 16) as i32;
    nonclient::hit_test(window, lparam) as u32
}

/// How a capture loop ended.
enum Ended {
    /// Its button released at this point.
    Released(Point),
    /// The capture lost, or the queue failing.
    Lost,
}

/// A capture loop of `window` until the release `release` (WM_LBUTTONUP or WM_RBUTTONUP): each
/// move handed to `moved`; the other mouse messages dropped, the rest dispatched. A WM_QUIT read
/// is posted again after.
fn capture_loop(window: usize, release: u32, mut moved: impl FnMut(Point)) -> Ended {
    mouse::set_capture(window);
    let mut quit = None;
    let ended = loop {
        let mut msg = Msg::default();
        match message::next_message(&mut msg) {
            None => break Ended::Lost,
            Some(false) => {
                quit = Some(msg.wparam);
                break Ended::Lost;
            }
            Some(true) if msg.message == release => break Ended::Released(msg.pt),
            Some(true) if msg.message == WM_MOUSEMOVE => moved(msg.pt),
            Some(true) if is_mouse(msg.message) => {}
            Some(true) => {
                message::dispatch(&msg, false);
            }
        }
        if mouse::get_capture() != window {
            break Ended::Lost;
        }
    };
    mouse::cancel_capture(window);
    if let Some(code) = quit {
        message::post_quit_message(code as i32);
    }
    ended
}

/// The default procedure's WM_NCLBUTTONDOWN: the press on `hit` at the screen point `lparam`, as
/// the module describes it.
pub fn left_down(window: usize, hit: u32, lparam: i32) {
    if let Some(command) = press_command(hit) {
        let _ = message::send(window, WM_SYSCOMMAND, command, lparam);
    } else if button_command(hit, 0).is_some() {
        track_button(window, hit, lparam);
    }
}

/// The default procedure's WM_NCLBUTTONDBLCLK: [`double_command`]'s command sent, the point as it
/// came.
pub fn left_double(window: usize, hit: u32, lparam: i32) {
    let style = crate::window::style_of(window).unwrap_or(0);
    if let Some(command) = double_command(hit, style) {
        let _ = message::send(window, WM_SYSCOMMAND, command, lparam);
    }
}

/// A press on the caption button `hit` tracked to its release ([`ButtonPress`]), its command sent
/// when it is released over the button.
pub fn track_button(window: usize, hit: u32, lparam: i32) {
    let Some(framed) = Framed::of(window) else {
        return;
    };
    let enabled = Caption::of(framed.style, framed.ex_style, framed.rect).is_some_and(|caption| {
        caption
            .buttons
            .iter()
            .flatten()
            .any(|&(button, _, enabled)| button.hit() == hit && enabled)
    });
    let Some(command) = button_command(hit, framed.style).filter(|_| enabled) else {
        return;
    };
    let mut press = ButtonPress::new(hit);
    nonclient::draw_pushed_button(window, hit, true);
    let ended = capture_loop(window, WM_LBUTTONUP, |pt| {
        if let Some(pushed) = press.moved(part_at(window, pt)) {
            nonclient::draw_pushed_button(window, hit, pushed);
        }
    });
    if press.pushed {
        nonclient::draw_pushed_button(window, hit, false);
    }
    if let Ended::Released(pt) = ended {
        if press.acts(part_at(window, pt)) {
            let _ = message::send(window, WM_SYSCOMMAND, command, lparam);
        }
    }
}

/// Whether `hit` is a part of the caption a right click opens the system menu on.
pub fn is_caption_part(hit: u32) -> bool {
    matches!(
        hit,
        HTCAPTION | HTSYSMENU | HTMINBUTTON | HTMAXBUTTON | HTCLOSE | HTHELP
    )
}

/// The default procedure's WM_NCRBUTTONDOWN: on the caption of a window that is not a child, the
/// right button tracked to its release, WM_CONTEXTMENU sent when the release is on the caption.
pub fn right_down(window: usize, hit: u32) {
    let style = crate::window::style_of(window).unwrap_or(WS_CHILD);
    if style & WS_CHILD != 0 || !is_caption_part(hit) {
        return;
    }
    if let Ended::Released(pt) = capture_loop(window, WM_RBUTTONUP, |_| {}) {
        if is_caption_part(part_at(window, pt)) {
            let lparam = (pt.x as u16 as u32 | (pt.y as u16 as u32) << 16) as i32;
            let _ = message::send(window, WM_CONTEXTMENU, window as u32, lparam);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use core::cell::RefCell;

    use rtl::nonclient::{HTBORDER, HTRIGHT, HTTOPLEFT};
    use rtl::user::{
        WM_CAPTURECHANGED,
        WM_CLOSE,
        WM_ENTERSIZEMOVE,
        WM_EXITSIZEMOVE,
        WM_GETMINMAXINFO,
        WM_LBUTTONDOWN,
        WM_MOVING,
        WM_NCLBUTTONDBLCLK,
        WM_NCLBUTTONDOWN,
        WM_NCRBUTTONDOWN,
        WM_SIZING,
    };

    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::imports::host::{procedure, wm};
    use crate::window::create_window_ex_a;

    std::thread_local! {
        /// The messages the recorder saw: the message, wParam, lParam (0 for WM_MOVING's and
        /// WM_SIZING's, whose rectangles [`crate::movesize`] keeps for the tests).
        pub(crate) static SEEN: RefCell<std::vec::Vec<(u32, u32, i32)>> = const { RefCell::new(std::vec::Vec::new()) };
    }

    /// A procedure recording the move, size and command messages (WM_CLOSE answered 0, the window
    /// kept), the others handed on to DefWindowProc.
    pub(crate) fn recorder(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        match message {
            // A structure's address does not survive the 32-bit lParam on the host: not read.
            WM_MOVING | WM_SIZING | WM_GETMINMAXINFO => {
                SEEN.with(|seen| seen.borrow_mut().push((message, wparam, 0)));
                return (message != WM_GETMINMAXINFO) as i32;
            }
            WM_SYSCOMMAND | WM_ENTERSIZEMOVE | WM_EXITSIZEMOVE | WM_CAPTURECHANGED
            | WM_CONTEXTMENU => SEEN.with(|seen| seen.borrow_mut().push((message, wparam, lparam))),
            WM_CLOSE => {
                SEEN.with(|seen| seen.borrow_mut().push((message, wparam, lparam)));
                return 0;
            }
            _ => {}
        }
        crate::message::def_window_proc_a(window as usize, message, wparam, lparam)
    }

    /// A shown window of `style` at (100, 80), 300 by 200, whose procedure is [`recorder`]; the
    /// records cleared.
    pub(crate) fn framed(style: u32) -> usize {
        let class = WndClass {
            wnd_proc: procedure(recorder) as usize,
            class_name: c"F2KNcMouse".as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the test's own, and its name.
        let window = unsafe {
            register_class_a(&class);
            create_window_ex_a(
                0,
                c"F2KNcMouse".as_ptr().cast(),
                core::ptr::null(),
                style | 0x1000_0000,
                100,
                80,
                300,
                200,
                0,
                0,
                0,
                0,
            )
        };
        assert_ne!(window, 0);
        SEEN.with(|seen| seen.borrow_mut().clear());
        crate::movesize::OFFERED.with(|offered| offered.borrow_mut().clear());
        window
    }

    /// The records since the last call.
    pub(crate) fn seen() -> std::vec::Vec<(u32, u32, i32)> {
        SEEN.with(|seen| seen.take())
    }

    /// The mouse messages `messages` posted to `window` at the screen point (`x`, `y`), as the
    /// capture's reads hand them over (time `time`).
    pub(crate) fn post_at(window: usize, messages: &[u32], x: i32, y: i32, time: u32) {
        wm(|wm| {
            for &message in messages {
                wm.post(
                    Msg {
                        hwnd: window as u32,
                        message,
                        pt: Point { x, y },
                        time,
                        ..Msg::default()
                    },
                    0,
                );
            }
        });
    }

    /// The screen point (`x`, `y`) as a non-client message's lParam.
    pub(crate) fn at(x: i32, y: i32) -> i32 {
        (x as u16 as u32 | (y as u16 as u32) << 16) as i32
    }

    /// The non-client message `message` on `hit` at (`x`, `y`), dispatched to `window`.
    pub(crate) fn nc(window: usize, message: u32, hit: u32, x: i32, y: i32) {
        let msg = Msg {
            hwnd: window as u32,
            message,
            wparam: hit,
            lparam: at(x, y),
            pt: Point { x, y },
            ..Msg::default()
        };
        message::dispatch(&msg, false);
    }

    /// An overlapped window (WS_OVERLAPPEDWINDOW).
    pub(crate) const OVERLAPPED: u32 = 0x00CF_0000;

    /// The window at (100, 80), 300 by 200: its caption bar is (104, 84)-(396, 102), the close
    /// button's cell x 378-395, the maximize button's 360-377, the minimize button's 342-359, the
    /// system menu's box x 104-121; the right sizing border x 396-399.
    pub(crate) const CLOSE: (i32, i32) = (387, 92);
    pub(crate) const MAXIMIZE: (i32, i32) = (369, 92);
    pub(crate) const CAPTION: (i32, i32) = (250, 92);
    pub(crate) const ICON: (i32, i32) = (110, 92);

    /// A press sends its command at once (the menu bar's, the caption's, a border's, the system
    /// menu's box's); a caption button's waits for its release; a double-click's command and a
    /// caption button's follow the window's state.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn the_hit_codes_commands() {
        assert_eq!(press_command(HTCAPTION), Some(0xF012));
        assert_eq!(press_command(HTLEFT), Some(0xF001));
        assert_eq!(press_command(HTTOPLEFT), Some(0xF004));
        assert_eq!(press_command(HTBOTTOMRIGHT), Some(0xF008));
        assert_eq!(press_command(HTSYSMENU), Some(0xF093));
        assert_eq!(press_command(HTMENU), Some(0xF095));
        assert_eq!(press_command(HTCLOSE), None);
        assert_eq!(press_command(HTBORDER), None);
        assert_eq!(button_command(HTCLOSE, 0), Some(SC_CLOSE));
        assert_eq!(button_command(HTMINBUTTON, 0), Some(SC_MINIMIZE));
        assert_eq!(button_command(HTMINBUTTON, WS_MINIMIZE), Some(SC_RESTORE));
        assert_eq!(button_command(HTMAXBUTTON, 0), Some(SC_MAXIMIZE));
        assert_eq!(button_command(HTMAXBUTTON, WS_MAXIMIZE), Some(SC_RESTORE));
        assert_eq!(button_command(HTHELP, 0), Some(SC_CONTEXTHELP));
        assert_eq!(button_command(HTCAPTION, 0), None);
        assert_eq!(double_command(HTCAPTION, WS_MAXIMIZEBOX), Some(SC_MAXIMIZE));
        assert_eq!(double_command(HTCAPTION, 0), None);
        let maximized = WS_MAXIMIZEBOX | WS_MAXIMIZE;
        assert_eq!(double_command(HTCAPTION, maximized), Some(SC_RESTORE));
        assert_eq!(double_command(HTCAPTION, WS_MINIMIZE), Some(SC_RESTORE));
        assert_eq!(double_command(HTSYSMENU, WS_SYSMENU), Some(SC_CLOSE));
        assert_eq!(double_command(HTRIGHT, WS_SYSMENU), None);
    }

    /// The button's look follows the pointer, changing only when it crosses the button's edge;
    /// the release acts over the button alone.
    #[test]
    fn a_pressed_button_follows_the_pointer() {
        let mut press = ButtonPress::new(HTCLOSE);
        assert!(press.pushed);
        assert_eq!(press.moved(HTCLOSE), None);
        assert_eq!(press.moved(HTCAPTION), Some(false));
        assert_eq!(press.moved(HTMAXBUTTON), None);
        assert_eq!(press.moved(HTCLOSE), Some(true));
        assert!(press.acts(HTCLOSE));
        assert!(!press.acts(HTMAXBUTTON));
    }

    /// A press on the close button released over it, after leaving it and coming back, sends
    /// SC_CLOSE (the press's point) once the capture is released, then WM_CLOSE; released away
    /// from it, nothing.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn the_close_button_acts_on_its_release_over_it() {
        let window = framed(OVERLAPPED);
        let (x, y) = CLOSE;
        post_at(window, &[WM_MOUSEMOVE], CAPTION.0, CAPTION.1, 0);
        post_at(window, &[WM_MOUSEMOVE, WM_LBUTTONUP], x + 2, y + 1, 0);
        nc(window, WM_NCLBUTTONDOWN, HTCLOSE, x, y);
        assert_eq!(
            seen(),
            [
                (WM_CAPTURECHANGED, 0, 0),
                (WM_SYSCOMMAND, SC_CLOSE, at(x, y)),
                (WM_CLOSE, 0, 0),
            ]
        );
        assert_eq!(mouse::get_capture(), 0);

        post_at(
            window,
            &[WM_MOUSEMOVE, WM_LBUTTONUP],
            CAPTION.0,
            CAPTION.1,
            0,
        );
        nc(window, WM_NCLBUTTONDOWN, HTCLOSE, x, y);
        assert_eq!(seen(), [(WM_CAPTURECHANGED, 0, 0)]);
    }

    /// The maximize button sends SC_MAXIMIZE; a disabled one (a window with a minimize box alone)
    /// takes no press.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn the_maximize_button_and_a_disabled_one() {
        let window = framed(OVERLAPPED);
        let (x, y) = MAXIMIZE;
        post_at(window, &[WM_LBUTTONUP], x, y, 0);
        nc(window, WM_NCLBUTTONDOWN, HTMAXBUTTON, x, y);
        assert_eq!(
            seen(),
            [
                (WM_CAPTURECHANGED, 0, 0),
                (WM_SYSCOMMAND, SC_MAXIMIZE, at(x, y)),
            ]
        );
        let calc = framed(0x00CA_0000);
        nc(calc, WM_NCLBUTTONDOWN, HTMAXBUTTON, x, y);
        assert!(seen().is_empty());
        assert_eq!(mouse::get_capture(), 0);
    }

    /// A double-click on the caption maximizes a window with a maximize box; on the system menu's
    /// box it closes the window.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn double_clicks() {
        let window = framed(OVERLAPPED);
        nc(window, WM_NCLBUTTONDBLCLK, HTCAPTION, CAPTION.0, CAPTION.1);
        let lparam = at(CAPTION.0, CAPTION.1);
        assert_eq!(seen().first(), Some(&(WM_SYSCOMMAND, SC_MAXIMIZE, lparam)));
        let window = framed(OVERLAPPED);
        nc(window, WM_NCLBUTTONDBLCLK, HTSYSMENU, ICON.0, ICON.1);
        let lparam = at(ICON.0, ICON.1);
        assert_eq!(
            seen(),
            [(WM_SYSCOMMAND, SC_CLOSE, lparam), (WM_CLOSE, 0, 0)]
        );
    }

    /// A right click on the caption sends WM_CONTEXTMENU at the release's point once the capture
    /// is released; released off the caption, nothing.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn a_right_click_on_the_caption_asks_for_the_context_menu() {
        let _one = crate::menuloop::tests::LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let window = framed(OVERLAPPED);
        post_at(window, &[WM_MOUSEMOVE], 300, 300, 0);
        post_at(window, &[WM_RBUTTONUP], 300, 300, 0);
        nc(window, WM_NCRBUTTONDOWN, HTCAPTION, CAPTION.0, CAPTION.1);
        assert_eq!(seen(), [(WM_CAPTURECHANGED, 0, 0)]);
        // A release on the caption: WM_CONTEXTMENU, whose default opens the system menu (here
        // closed at once by a press away from it).
        post_at(window, &[WM_RBUTTONUP], CAPTION.0 + 5, CAPTION.1, 0);
        post_at(window, &[WM_LBUTTONDOWN], 10, 400, 0);
        nc(window, WM_NCRBUTTONDOWN, HTCAPTION, CAPTION.0, CAPTION.1);
        let seen = seen();
        assert_eq!(
            seen[..2],
            [
                (WM_CAPTURECHANGED, 0, 0),
                (WM_CONTEXTMENU, window as u32, at(CAPTION.0 + 5, CAPTION.1)),
            ]
        );
    }
}
