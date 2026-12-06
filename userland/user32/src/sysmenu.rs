//! The system menu's loop: the window menu (GetSystemMenu's copy) shown and tracked by the menu
//! loop ([`crate::menuloop`]), as Windows 2000's default procedure opens it:
//!
//! - a press on the system menu's box (WM_SYSCOMMAND SC_MOUSEMENU | HTSYSMENU): under the box,
//!   nothing selected; a second press on the box within the double-click time closes the window
//!   (SC_CLOSE), a later one closes the menu;
//! - Alt+Space (SC_KEYMENU with a space): under the box, its first item selected;
//! - the default procedure's WM_CONTEXTMENU on the caption (a right click there): at the point, as
//!   TrackPopupMenu opens a popup (WM_ENTERMENULOOP TRUE), the right button choosing too.
//!
//! Before it opens, the items are enabled as the window's state allows (Windows 2000's
//! xxxSetSysMenu): Restore for a minimized or maximized window, Move unless maximized, Size for a
//! sizing border neither minimized nor maximized, Minimize with a minimize box unless minimized,
//! Maximize with a maximize box unless maximized, Close always; the others grayed. The owner gets
//! WM_INITMENU and WM_INITMENUPOPUP (the menu, position 0, the system menu flag in lParam's high
//! word), its selections carry MF_SYSMENU, and the command chosen is posted to it as WM_SYSCOMMAND
//! (the pointer's screen point in lParam), which the default procedure carries out.

use core::sync::atomic::Ordering;

use rtl::gdi::Point;
use rtl::menu::{MF_BYCOMMAND, MF_GRAYED};
use rtl::nonclient::{Caption, HTSYSMENU};
use rtl::user::{
    SC_CLOSE,
    SC_MAXIMIZE,
    SC_MINIMIZE,
    SC_MOVE,
    SC_RESTORE,
    SC_SIZE,
    WM_ENTERMENULOOP,
    WM_INITMENU,
    WM_INITMENUPOPUP,
    WM_SYSCOMMAND,
    WS_CHILD,
    WS_MAXIMIZE,
    WS_MAXIMIZEBOX,
    WS_MINIMIZE,
    WS_MINIMIZEBOX,
    WS_THICKFRAME,
};

use crate::menubar::{begin_loop, END_MENU};
use crate::menuloop::{End, SystemLoop, Tracker};
use crate::nonclient::Framed;
use crate::{imports, menu, message, mouse, ncmouse};

/// MF_ENABLED: an item neither grayed nor disabled.
const MF_ENABLED: u32 = 0;

/// The system menu's commands and whether a window of `style` allows each, as the module gives it.
pub fn allowed(style: u32) -> [(u32, bool); 6] {
    let minimized = style & WS_MINIMIZE != 0;
    let maximized = style & WS_MAXIMIZE != 0;
    [
        (SC_RESTORE, minimized || maximized),
        (SC_MOVE, !maximized),
        (
            SC_SIZE,
            style & WS_THICKFRAME != 0 && !minimized && !maximized,
        ),
        (SC_MINIMIZE, style & WS_MINIMIZEBOX != 0 && !minimized),
        (SC_MAXIMIZE, style & WS_MAXIMIZEBOX != 0 && !maximized),
        (SC_CLOSE, true),
    ]
}

/// The window's system menu, its items enabled as its state allows; none for a window without one.
fn prepared(framed: &Framed) -> Option<usize> {
    let menu = menu::get_system_menu(framed.handle, 0);
    if menu == 0 {
        return None;
    }
    for (command, allowed) in allowed(framed.style) {
        let state = if allowed { MF_ENABLED } else { MF_GRAYED };
        menu::enable_menu_item(menu, command, MF_BYCOMMAND | state);
    }
    Some(menu)
}

/// How the loop opens.
#[derive(Clone, Copy)]
enum Opening {
    /// A press on the box, at this time.
    Press(u32),
    /// Alt+Space.
    Keyboard,
    /// A right click on the caption, at this point.
    Context(Point),
}

/// The system menu of `window` shown and its loop run, as `opening` opens it.
fn track(window: usize, opening: Opening) {
    let Some(framed) = Framed::of(window) else {
        return;
    };
    if framed.style & WS_CHILD != 0 {
        return;
    }
    let Some(menu) = prepared(&framed) else {
        return;
    };
    let caption = Caption::of(framed.style, framed.ex_style, framed.rect);
    let icon = caption.and_then(|caption| caption.system_menu);
    let under = match (caption, icon) {
        (_, Some(icon)) => Point {
            x: icon.left,
            y: icon.bottom,
        },
        (Some(caption), None) => Point {
            x: caption.bar.left,
            y: caption.bar.bottom,
        },
        (None, None) => Point {
            x: framed.rect.left,
            y: framed.rect.top,
        },
    };
    let (at, system, mouse_held) = match opening {
        Opening::Press(time) => (
            under,
            SystemLoop {
                icon,
                pressed: time,
                tracked: false,
            },
            true,
        ),
        Opening::Keyboard => (
            under,
            SystemLoop {
                icon: None,
                pressed: 0,
                tracked: false,
            },
            false,
        ),
        Opening::Context(point) => (
            point,
            SystemLoop {
                icon: None,
                pressed: 0,
                tracked: true,
            },
            true,
        ),
    };
    if !begin_loop(window) {
        return;
    }
    END_MENU.store(0, Ordering::Release);
    let mut tracker = Tracker::new(window, 0);
    tracker.system = Some(system);
    tracker.mouse = mouse_held;
    tracker.right_chooses = matches!(opening, Opening::Context(_));
    mouse::set_capture(window);
    let _ = message::send(window, WM_ENTERMENULOOP, system.tracked as u32, 0);
    let _ = message::send(window, WM_INITMENU, menu as u32, 0);
    let _ = message::send(window, WM_INITMENUPOPUP, menu as u32, 1 << 16);
    if !tracker.show(menu, at.x, at.y, 0) {
        tracker.end = End::Cancelled;
    } else if !mouse_held {
        if let Some(first) = tracker.next_item(None, true) {
            tracker.select_item(first);
        }
    }
    let quit = tracker.run();
    if let End::Command(id) = tracker.end {
        // The cursor's place, packed as a message's point.
        let at = imports::thread_state(rtl::user::THREAD_STATE_CURSOR_POS).unwrap_or(0);
        let lparam = at as i32;
        let _ = imports::post_message(window, WM_SYSCOMMAND, id & 0xFFFF, lparam);
    }
    if let Some(code) = quit {
        message::post_quit_message(code as i32);
    }
}

/// WM_SYSCOMMAND's SC_MOUSEMENU | HTSYSMENU: the system menu opened by a press on its box.
pub fn track_mouse(window: usize) {
    track(window, Opening::Press(message::get_message_time() as u32));
}

/// WM_SYSCOMMAND's SC_KEYMENU with a space (Alt+Space): the system menu opened from the keyboard.
pub fn track_keyboard(window: usize) {
    track(window, Opening::Keyboard);
}

/// The default procedure's WM_CONTEXTMENU for a window that is not a child: on its caption (lParam
/// the screen point), the system menu opened there; elsewhere (or from the keyboard, lParam -1)
/// nothing.
pub fn context_menu(window: usize, lparam: i32) {
    if lparam == -1 {
        return;
    }
    let hit = crate::nonclient::hit_test(window, lparam) as u32;
    if ncmouse::is_caption_part(hit) {
        track(window, Opening::Context(crate::movesize::point_of(lparam)));
    }
}

/// Whether the command `wparam` of a WM_SYSCOMMAND opens the system menu from a press on its box.
pub fn is_box_press(wparam: u32) -> bool {
    wparam & 0xFFF0 == crate::menumouse::SC_MOUSEMENU && wparam & 0xF == HTSYSMENU
}

#[cfg(test)]
mod tests {
    use rtl::gdi::Rect;
    use rtl::user::{
        Msg,
        VK_DOWN,
        VK_RETURN,
        WM_CAPTURECHANGED,
        WM_EXITMENULOOP,
        WM_KEYDOWN,
        WM_LBUTTONDOWN,
        WM_LBUTTONUP,
        WM_MENUSELECT,
        WM_MOUSEMOVE,
        WM_NCLBUTTONDOWN,
        WM_SYSCHAR,
        WM_UNINITMENUPOPUP,
    };

    use super::*;
    use crate::imports::host::wm;
    use crate::menuloop::tests::{window_with_menu, Step, IDLE, LOOPS, SEEN};

    /// The system menu's box of the menu loop tests' window, and a point in it.
    const ICON: Point = Point { x: 110, y: 92 };

    fn lparam(pt: Point) -> i32 {
        (pt.x as u16 as u32 | (pt.y as u16 as u32) << 16) as i32
    }

    /// The mouse messages `messages` posted to `window` at `pt`, at `time`.
    fn post(window: usize, messages: &[u32], pt: Point, time: u32) {
        wm(|wm| {
            for &message in messages {
                wm.post(
                    Msg {
                        hwnd: window as u32,
                        message,
                        pt,
                        time,
                        ..Msg::default()
                    },
                    0,
                );
            }
        });
    }

    /// The centre of the shown system menu's item at `position`.
    fn centre(menu: usize, position: u32) -> Point {
        let mut rect = Rect::default();
        // SAFETY: the test's own RECT.
        let found = unsafe { crate::menubar::get_menu_item_rect(0, menu, position, &mut rect) };
        assert_eq!(found, 1, "item {position} shown");
        Point {
            x: (rect.left + rect.right) / 2,
            y: (rect.top + rect.bottom) / 2,
        }
    }

    /// A press on the system menu's box, dispatched at `time`, and the loop it runs to its end:
    /// the messages seen.
    fn press_box(window: usize, time: u32) -> std::vec::Vec<(u32, u32, i32)> {
        SEEN.with(|seen| seen.borrow_mut().clear());
        wm(|wm| wm.message_time = time);
        let msg = Msg {
            hwnd: window as u32,
            message: WM_NCLBUTTONDOWN,
            wparam: HTSYSMENU,
            lparam: lparam(ICON),
            pt: ICON,
            time,
            ..Msg::default()
        };
        message::dispatch(&msg, false);
        assert!(
            IDLE.with(|idle| idle.borrow().is_empty()),
            "every step taken"
        );
        SEEN.with(|seen| seen.take())
    }

    /// The next message posted.
    fn next() -> Msg {
        let mut msg = Msg::default();
        assert_eq!(message::next_message(&mut msg), Some(true));
        msg
    }

    /// The items a window's state allows, as Windows 2000's xxxSetSysMenu enables them.
    #[test]
    fn the_items_follow_the_state() {
        let enabled = |style: u32| -> std::vec::Vec<u32> {
            allowed(style)
                .into_iter()
                .filter(|&(_, on)| on)
                .map(|(command, _)| command)
                .collect()
        };
        assert_eq!(
            enabled(0x00CF_0000),
            [SC_MOVE, SC_SIZE, SC_MINIMIZE, SC_MAXIMIZE, SC_CLOSE]
        );
        assert_eq!(
            enabled(0x00CF_0000 | WS_MAXIMIZE),
            [SC_RESTORE, SC_MINIMIZE, SC_CLOSE]
        );
        assert_eq!(
            enabled(0x00CF_0000 | WS_MINIMIZE),
            [SC_RESTORE, SC_MOVE, SC_MAXIMIZE, SC_CLOSE]
        );
        // Calculator's: a minimize box alone, no sizing border.
        assert_eq!(enabled(0x00CA_0000), [SC_MOVE, SC_MINIMIZE, SC_CLOSE]);
    }

    /// A press on the box opens the system menu under it (SC_MOUSEMENU | HTSYSMENU, the loop's
    /// messages with the system menu flag), Restore grayed; a move onto Move selects it
    /// (MF_SYSMENU) and a click chooses it, posted as WM_SYSCOMMAND.
    ///
    /// Pins: user32.DefWindowProcA, user32.GetSystemMenu
    #[test]
    fn a_click_on_the_box_opens_the_system_menu() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, _, _) = window_with_menu();
        let menu = menu::get_system_menu(window, 0);
        post(window, &[WM_LBUTTONUP], ICON, 1010);
        let steps: std::vec::Vec<Step> = std::vec![
            std::boxed::Box::new(move || post(window, &[WM_MOUSEMOVE], centre(menu, 1), 1100)),
            std::boxed::Box::new(move || {
                post(
                    window,
                    &[WM_LBUTTONDOWN, WM_LBUTTONUP],
                    centre(menu, 1),
                    1200,
                )
            }),
        ];
        IDLE.with(|idle| idle.borrow_mut().extend(steps));
        let seen = press_box(window, 1000);
        assert_eq!(
            seen,
            [
                (WM_SYSCOMMAND, 0xF093, lparam(ICON)),
                (WM_ENTERMENULOOP, 0, 0),
                (WM_INITMENU, menu as u32, 0),
                (WM_INITMENUPOPUP, menu as u32, 1 << 16),
                (WM_MENUSELECT, SC_MOVE | 0xA080 << 16, menu as i32),
                (WM_UNINITMENUPOPUP, menu as u32, 0),
                (WM_CAPTURECHANGED, 0, 0),
                (WM_MENUSELECT, 0xFFFF << 16, 0),
                (WM_EXITMENULOOP, 0, 0),
            ]
        );
        let msg = next();
        assert_eq!((msg.message, msg.wparam), (WM_SYSCOMMAND, SC_MOVE));
        assert_eq!(
            menu::get_menu_state(menu, SC_RESTORE, 0) & MF_GRAYED,
            MF_GRAYED
        );
        assert_eq!(menu::get_menu_state(menu, SC_SIZE, 0) & MF_GRAYED, 0);
    }

    /// A second press on the box soon after the first closes the window (SC_CLOSE posted); a
    /// later one closes the menu alone.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn a_double_click_on_the_box_closes_the_window() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, _, _) = window_with_menu();
        post(window, &[WM_LBUTTONUP, WM_LBUTTONDOWN], ICON, 1200);
        let seen = press_box(window, 1000);
        assert_eq!(seen.last(), Some(&(WM_EXITMENULOOP, 0, 0)));
        let msg = next();
        assert_eq!((msg.message, msg.wparam), (WM_SYSCOMMAND, SC_CLOSE));

        post(window, &[WM_LBUTTONUP, WM_LBUTTONDOWN], ICON, 3000);
        let _ = press_box(window, 1000);
        assert!(!message::queue_holds_message(), "no command");
    }

    /// Alt+Space opens the system menu with its first item selected; Down and Enter choose Move.
    ///
    /// Pins: user32.DefWindowProcA
    #[test]
    fn alt_space_opens_the_system_menu() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, _, _) = window_with_menu();
        let menu = menu::get_system_menu(window, 0);
        for vk in [VK_DOWN, VK_RETURN] {
            let _ = imports::post_message(window, WM_KEYDOWN, vk, 0);
        }
        SEEN.with(|seen| seen.borrow_mut().clear());
        let _ = message::send(window, WM_SYSCHAR, 0x20, 1 << 29);
        let seen = SEEN.with(|seen| seen.take());
        assert_eq!(seen[0], (WM_SYSCOMMAND, rtl::user::SC_KEYMENU, 0x20));
        assert_eq!(
            seen[4],
            (WM_MENUSELECT, SC_RESTORE | 0x2081 << 16, menu as i32)
        );
        assert_eq!(
            seen[5],
            (WM_MENUSELECT, SC_MOVE | 0x2080 << 16, menu as i32)
        );
        let msg = next();
        assert_eq!((msg.message, msg.wparam), (WM_SYSCOMMAND, SC_MOVE));
    }
}
