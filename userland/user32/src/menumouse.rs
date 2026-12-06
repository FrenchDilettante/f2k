//! The menu loop's mouse half ([`crate::menuloop`]), as Windows 2000's xxxHandleMenuMessages
//! serves the mouse, and the loop the default window procedure runs for WM_SYSCOMMAND's
//! SC_MOUSEMENU (a press on the menu bar: DefWindowProc's WM_NCLBUTTONDOWN on HTMENU sends it,
//! wParam SC_MOUSEMENU | HTMENU, lParam the press's screen point).
//!
//! The loop holds the capture, so the mouse's messages reach it as the owner's client messages;
//! it reads the point each was made at (the message's `pt`, on the screen) and finds what lies
//! there: an item of an open popup (or the popup's frame), an item of the bar, or nothing of the
//! menus. Every mouse message puts the loop in the mouse's hands (Windows 2000's MOUSEHOLD): its
//! selections carry MF_MOUSESELECT in WM_MENUSELECT, and a popup it opens has nothing selected; a
//! key gives the loop back to the keyboard.
//! - A press on a bar item selects it and opens its popup at once, the popup open before closed
//!   (WM_UNINITMENUPOPUP, WM_MENUSELECT, WM_INITMENUPOPUP); a press on the bar item whose popup is
//!   open does nothing: the popup stays open and the loop runs on. A press on a popup's item
//!   selects it and opens its popup at once. A press outside every menu ends the loop, and the
//!   press itself still reaches the window under it, once the end's messages are sent (the release
//!   that follows reaches it too, the loop over).
//! - A move onto a bar item selects it — the bar item whose popup was open selected again before
//!   it, as the popups switch — its popup opened when a popup was open (or a button is down: the
//!   drag of a press on the bar); onto a popup's item selects it (a separator selected unseen, no
//!   MF_HILITE on it, a grayed item highlighted), and after the menu show delay
//!   (SPI_GETMENUSHOWDELAY, 400 ms, Windows 2000's default: [`MENU_SHOW_DELAY`]) the item's popup
//!   opens and another item's popup open below closes (Windows 2000's timer on the popup window);
//!   moving back onto the item whose popup is open keeps it. A move off every menu removes the
//!   innermost popup's selection when it opens no popup.
//! - A release chooses the item under it when it is the one selected: a command not grayed or
//!   disabled ends the loop with it; a grayed item, a separator or the popup's frame does nothing,
//!   the menu staying open (Enter on a grayed item ends the loop instead: menus `keychar`); a popup
//!   item opens its popup; a release on the bar item whose popup is open (a second click on it)
//!   does nothing, the loop running on.
//! - The left button chooses; the right too in a TrackPopupMenu with TPM_RIGHTBUTTON (otherwise its
//!   press selects, and outside the menus cancels). The middle button does nothing.

use rtl::gdi::{Point, Rect};
use rtl::user::{
    Msg,
    NC_MOUSE_OFFSET,
    WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN,
    WM_LBUTTONUP,
    WM_MBUTTONDBLCLK,
    WM_MOUSEMOVE,
    WM_NCMOUSEMOVE,
    WM_RBUTTONDBLCLK,
    WM_RBUTTONDOWN,
    WM_RBUTTONUP,
};

use crate::menubar::*;
use crate::menuloop::*;
use crate::nonclient::Framed;
use crate::{message, window};

/// The system command a press on the menu bar sends (winuser.h's SC_MOUSEMENU), the hit-test code
/// in its low bits.
pub const SC_MOUSEMENU: u32 = 0xF090;

/// The menu show timer's id, set on a popup's window (Windows 2000's IDSYS_MNSHOW stands for it).
pub(crate) const MENU_TIMER: u32 = 0xFFFE;

/// SPI_GETMENUSHOWDELAY: how long the mouse rests on an item before its popup opens, in
/// milliseconds; Windows 2000's default, which F2K keeps no setting for.
pub const MENU_SHOW_DELAY: u32 = 400;

/// What lies under a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    /// None of the menus.
    Off,
    /// The bar's item.
    Bar(u32),
    /// The popup at this level: its item, none on its frame.
    Popup(usize, Option<u32>),
}

/// Whether `message` is one of the mouse's, the loop's to serve: a move or a button's message,
/// client or non-client (the wheel is dispatched).
pub(crate) fn is_mouse(message: u32) -> bool {
    (WM_MOUSEMOVE..=WM_MBUTTONDBLCLK).contains(&message)
        || (WM_NCMOUSEMOVE..=WM_MBUTTONDBLCLK - NC_MOUSE_OFFSET).contains(&message)
}

/// The screen point a WM_SYSCOMMAND's lParam carries.
fn point_of(lparam: i32) -> Point {
    Point {
        x: i32::from(lparam as u16 as i16),
        y: i32::from((lparam >> 16) as u16 as i16),
    }
}

impl Tracker {
    /// What lies at the screen point `pt`: the innermost popup holding it first.
    fn hit(&self, pt: Point) -> Hit {
        for level in (0..self.depth).rev() {
            let Level { menu, window, .. } = self.levels[level];
            let Ok(info) = window::window_info(window) else {
                continue;
            };
            if !info.window.contains(pt.x, pt.y) {
                continue;
            }
            if !info.client.contains(pt.x, pt.y) {
                return Hit::Popup(level, None);
            }
            let width = info.client.right - info.client.left;
            let (x, y) = (pt.x - info.client.left, pt.y - info.client.top);
            let found = with_menu_dc(|dc| {
                (0..count(menu)).find(|&index| {
                    popup_item(dc, menu, index, width).is_some_and(|rect| rect.contains(x, y))
                })
            });
            return Hit::Popup(level, found.flatten());
        }
        if self.tracks_popup() {
            return Hit::Off;
        }
        let bar = Framed::of(self.owner).and_then(|framed| framed.frame().menu_bar(framed.rect));
        let Some(bar) = bar.filter(|bar: &Rect| bar.contains(pt.x, pt.y)) else {
            return Hit::Off;
        };
        let found = with_menu_dc(|dc| {
            (0..count(self.bar)).find(|&index| {
                bar_item(dc, self.bar, bar, index).is_some_and(|rect| rect.contains(pt.x, pt.y))
            })
        });
        found.flatten().map_or(Hit::Off, Hit::Bar)
    }

    /// A mouse message the loop read, as its point and button call for.
    pub(crate) fn mouse_message(&mut self, msg: &Msg) {
        self.mouse = true;
        let client = if msg.message < WM_MOUSEMOVE {
            msg.message + NC_MOUSE_OFFSET
        } else {
            msg.message
        };
        if matches!(client, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) && self.on_system_box(msg) {
            return;
        }
        match client {
            WM_MOUSEMOVE => self.mouse_move(msg.pt),
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => self.press_down(msg, true),
            WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => self.press_down(msg, self.right_chooses),
            WM_LBUTTONUP => self.release(msg.pt, true),
            WM_RBUTTONUP => self.release(msg.pt, self.right_chooses),
            _ => {}
        }
    }

    /// A button pressed at `msg`'s point (`chooses`: one whose release may choose). A press
    /// outside every menu ends the loop — and the press itself is kept, to reach the window under
    /// it once the end's messages are sent.
    fn press_down(&mut self, msg: &Msg, chooses: bool) {
        if self.hit(msg.pt) == Hit::Off {
            self.end = End::Cancelled;
            self.deliver = Some(*msg);
            return;
        }
        self.press(msg.pt, chooses);
    }

    /// A left press in the system menu's loop on the box whose press opened it: the loop ended,
    /// with SC_CLOSE when the press doubles the opening one (within the double-click time), as
    /// Windows 2000's menu loop closes the window on a double-click on the box; whether it was one.
    fn on_system_box(&mut self, msg: &Msg) -> bool {
        let Some(SystemLoop {
            icon: Some(icon),
            pressed,
            ..
        }) = self.system
        else {
            return false;
        };
        if !icon.contains(msg.pt.x, msg.pt.y) {
            return false;
        }
        self.end = if msg.time.wrapping_sub(pressed) < crate::mouse::get_double_click_time() {
            End::Command(rtl::user::SC_CLOSE)
        } else {
            End::Cancelled
        };
        true
    }

    /// The popups closed down to `levels` open (the bar's popup and those below it closed for 0),
    /// the show timer stopped.
    fn close_to(&mut self, levels: usize) {
        self.stop_timer();
        while self.depth > levels {
            self.close();
        }
    }

    /// The bar item `index` selected for the mouse, the popups open closed first — the bar item
    /// whose popup was open selected again before the new one, as the popups switch — and its
    /// popup opened when `opens`.
    fn point_at_bar(&mut self, index: u32, opens: bool) {
        let was_open = self.depth > 0;
        let old = self.bar_selected;
        self.close_to(0);
        if was_open {
            if let Some(old) = old {
                if old != index {
                    self.reselect_bar(old);
                }
            }
        }
        self.select_bar(index);
        if opens {
            self.open();
        }
    }

    /// The mouse on the item `index` of the popup at `level`: the menus above it selecting the
    /// items that lead to it, the item selected, the show timer set when a popup below must close
    /// or the item's own open.
    fn point_at(&mut self, level: usize, index: u32) {
        if self.pending.is_some_and(|pending| pending < level) {
            self.stop_timer();
        }
        for above in 0..level {
            let from = self.levels[above + 1].from;
            if self.levels[above].selected != Some(from) {
                self.select_at(above, Some(from));
            }
        }
        let Level { menu, selected, .. } = self.levels[level];
        let child_from = (self.depth > level + 1).then(|| self.levels[level + 1].from);
        if selected == Some(index) {
            if child_from == Some(index) && self.pending == Some(level) {
                self.stop_timer();
            }
            return;
        }
        self.select_at(level, Some(index));
        let opens = item(menu, index).is_some_and(|answer| opens_popup(&answer));
        if child_from.is_some() || opens {
            self.start_timer(level);
        } else if self.pending == Some(level) {
            self.stop_timer();
        }
    }

    /// The mouse moved to `pt`.
    fn mouse_move(&mut self, pt: Point) {
        match self.hit(pt) {
            Hit::Bar(index) => {
                if self.bar_selected != Some(index) {
                    let opens = self.depth > 0 || self.dropped || self.pressed;
                    self.point_at_bar(index, opens);
                }
            }
            Hit::Popup(level, Some(index)) => self.point_at(level, index),
            Hit::Popup(_, None) | Hit::Off => self.leave(),
        }
    }

    /// The mouse off the items: the innermost popup's selection removed, unless it opens a popup.
    fn leave(&mut self) {
        let Some(level) = self.depth.checked_sub(1) else {
            return;
        };
        let Some(index) = self.levels[level].selected else {
            return;
        };
        let menu = self.levels[level].menu;
        if item(menu, index).is_some_and(|answer| opens_popup(&answer)) {
            return;
        }
        if self.pending == Some(level) {
            self.stop_timer();
        }
        self.select_at(level, None);
    }

    /// A button pressed at `pt` (`chooses`: one whose release may choose).
    fn press(&mut self, pt: Point, chooses: bool) {
        match self.hit(pt) {
            Hit::Off => self.end = End::Cancelled,
            Hit::Bar(index) => {
                // The bar item whose popup is open pressed again: nothing, the popup stays open.
                if !(self.bar_selected == Some(index) && self.depth > 0) {
                    self.point_at_bar(index, true);
                }
                self.pressed = chooses;
            }
            Hit::Popup(level, Some(index)) => {
                self.point_at(level, index);
                let child_from = (self.depth > level + 1).then(|| self.levels[level + 1].from);
                if child_from.is_some_and(|from| from != index) {
                    self.close_to(level + 1);
                }
                if self.depth == level + 1 {
                    self.stop_timer();
                    if item(self.levels[level].menu, index).is_some_and(|a| opens_popup(&a)) {
                        self.open();
                    }
                }
                self.pressed = chooses;
            }
            Hit::Popup(_, None) => self.pressed = chooses,
        }
    }

    /// A button released at `pt` (`chooses`: one that may choose).
    fn release(&mut self, pt: Point, chooses: bool) {
        self.pressed = false;
        if !chooses {
            return;
        }
        match self.hit(pt) {
            Hit::Bar(index) if self.bar_selected == Some(index) => {
                if let Some(answer) = item(self.bar, index) {
                    if answer.submenu == 0 && !is_dimmed(&answer) && !is_separator(&answer) {
                        self.end = End::Command(answer.id);
                    }
                }
            }
            Hit::Popup(level, Some(index)) if self.levels[level].selected == Some(index) => {
                let Some(answer) = item(self.levels[level].menu, index) else {
                    return;
                };
                if answer.submenu != 0 {
                    if self.depth == level + 1 && opens_popup(&answer) {
                        self.stop_timer();
                        self.open();
                    }
                } else if !is_dimmed(&answer) && !is_separator(&answer) {
                    self.end = End::Command(answer.id);
                }
            }
            _ => {}
        }
    }

    /// The show timer set on the popup at `level`, to settle it after the menu show delay.
    fn start_timer(&mut self, level: usize) {
        self.stop_timer();
        message::set_timer(self.levels[level].window, MENU_TIMER, MENU_SHOW_DELAY, 0);
        self.pending = Some(level);
    }

    /// The show timer stopped, if one is set.
    fn stop_timer(&mut self) {
        if let Some(level) = self.pending.take() {
            if level < self.depth {
                message::kill_timer(self.levels[level].window, MENU_TIMER);
            }
        }
    }

    /// Whether `msg` is the show timer come due on one of the loop's popups.
    pub(crate) fn is_show_timer(&self, msg: &Msg) -> bool {
        msg.wparam == MENU_TIMER
            && self.levels[..self.depth]
                .iter()
                .any(|level| level.window == msg.hwnd as usize)
    }

    /// The show timer come due on `popup`: the popup it was set for settled, the popups below it
    /// that its selected item did not open closed, that item's popup opened.
    pub(crate) fn settle(&mut self, popup: usize) {
        let Some(level) = self.pending else {
            message::kill_timer(popup, MENU_TIMER);
            return;
        };
        self.stop_timer();
        let selected = self.levels[level].selected;
        if self.depth > level + 1 && Some(self.levels[level + 1].from) != selected {
            self.close_to(level + 1);
        }
        let menu = self.levels[level].menu;
        let opens = selected
            .and_then(|index| item(menu, index))
            .is_some_and(|a| opens_popup(&a));
        if self.depth == level + 1 && opens {
            self.open();
        }
    }
}

/// Whether the item opens a popup the mouse may open: one not grayed or disabled.
fn opens_popup(answer: &rtl::menu::MenuItemAnswer) -> bool {
    answer.submenu != 0 && !is_dimmed(answer)
}

/// The menu loop of `owner`'s menu bar begun by a press on it (WM_SYSCOMMAND's SC_MOUSEMENU, the
/// press's screen point in `lparam`), run to its end: the bar item pressed selected and its popup
/// opened, a press on no item ending the loop at once. Nothing for a window without a menu bar,
/// or while another loop runs in the process.
pub fn track_mouse(owner: usize, lparam: i32) {
    let Some(mut tracker) = begin_bar_loop(owner) else {
        return;
    };
    tracker.mouse = true;
    tracker.press(point_of(lparam), true);
    tracker.run_bar_loop();
}

#[cfg(test)]
mod tests {
    use rtl::nonclient::HTMENU;
    use rtl::testing::wide_z;
    use rtl::user::{
        WM_CAPTURECHANGED,
        WM_COMMAND,
        WM_ENTERMENULOOP,
        WM_EXITMENULOOP,
        WM_INITMENU,
        WM_INITMENUPOPUP,
        WM_MENUSELECT,
        WM_NCLBUTTONDOWN,
        WM_SYSCOMMAND,
        WM_TIMER,
        WM_UNINITMENUPOPUP,
    };

    use super::*;
    use crate::imports::host::wm;
    use crate::menuloop::tests::*;

    /// The centre of the item at `position` of `menu`: of `window`'s bar, or (`window` 0) of the
    /// popup the loop shows.
    fn centre(window: usize, menu: usize, position: u32) -> Point {
        let mut rect = Rect::default();
        // SAFETY: the test's own RECT.
        let found = unsafe { get_menu_item_rect(window, menu, position, &mut rect) };
        assert_eq!(found, 1, "item {position} of {menu:#x} found");
        Point {
            x: (rect.left + rect.right) / 2,
            y: (rect.top + rect.bottom) / 2,
        }
    }

    /// The mouse messages `messages` posted to `window` at `pt`, as the capture's reads hand them
    /// over.
    fn post(window: usize, messages: &[u32], pt: Point) {
        wm(|wm| {
            for &message in messages {
                wm.post(
                    Msg {
                        hwnd: window as u32,
                        message,
                        pt,
                        ..Msg::default()
                    },
                    0,
                );
            }
        });
    }

    /// The menu show timer come due on the popup at `level`.
    fn show_timer(level: usize) {
        let popup = SHOWN[level].load(core::sync::atomic::Ordering::Acquire) as usize;
        let _ = crate::imports::post_message(popup, WM_TIMER, MENU_TIMER, 0);
    }

    /// The steps taken at the loop's idle moments, in order.
    fn steps(steps: std::vec::Vec<Step>) {
        IDLE.with(|idle| idle.borrow_mut().extend(steps));
    }

    /// A press on `window`'s bar at `pt`, as the window's queue hands it over, and the loop it runs
    /// to its end: the menu messages seen.
    fn press_bar(window: usize, pt: Point) -> std::vec::Vec<(u32, u32, i32)> {
        SEEN.with(|seen| seen.borrow_mut().clear());
        let lparam = (pt.x as u16 as u32 | (pt.y as u16 as u32) << 16) as i32;
        let msg = Msg {
            hwnd: window as u32,
            message: WM_NCLBUTTONDOWN,
            wparam: HTMENU,
            lparam,
            pt,
            ..Msg::default()
        };
        message::dispatch(&msg, false);
        assert!(
            IDLE.with(|idle| idle.borrow().is_empty()),
            "every step taken"
        );
        assert_eq!(loop_owner(), 0);
        SEEN.with(|seen| seen.take())
    }

    /// The next message the queue holds.
    fn next() -> Msg {
        let mut msg = Msg::default();
        assert_eq!(message::next_message(&mut msg), Some(true));
        msg
    }

    /// The end's messages: the popups closed, the capture released, the menu-closed
    /// WM_MENUSELECT, WM_EXITMENULOOP.
    fn ending(popups: &[usize]) -> std::vec::Vec<(u32, u32, i32)> {
        let mut end: std::vec::Vec<_> = popups
            .iter()
            .map(|&popup| (WM_UNINITMENUPOPUP, popup as u32, 0))
            .collect();
        end.extend([
            (WM_CAPTURECHANGED, 0, 0),
            (WM_MENUSELECT, 0xFFFF << 16, 0),
            (WM_EXITMENULOOP, 0, 0),
        ]);
        end
    }

    /// The end's messages when the loop was ended from outside (EndMenu): the capture released
    /// before the popups close.
    fn ending_externally(popups: &[usize]) -> std::vec::Vec<(u32, u32, i32)> {
        let mut end: std::vec::Vec<_> = std::vec![(WM_CAPTURECHANGED, 0, 0)];
        end.extend(
            popups
                .iter()
                .map(|&popup| (WM_UNINITMENUPOPUP, popup as u32, 0)),
        );
        end.extend([(WM_MENUSELECT, 0xFFFF << 16, 0), (WM_EXITMENULOOP, 0, 0)]);
        end
    }

    /// The mouse's selection word: an item's id (a popup's position) and its flags with
    /// MF_HILITE and MF_MOUSESELECT.
    fn mouse_select(id: u32, flags: u32, menu: usize) -> (u32, u32, i32) {
        (WM_MENUSELECT, id | (0x8080 | flags) << 16, menu as i32)
    }

    /// A click on File opens its popup (WM_SYSCOMMAND SC_MOUSEMENU | HTMENU first, nothing
    /// selected in it); the release on File leaves it open; a move onto New selects it, and a
    /// click on it chooses it, its WM_COMMAND posted after the loop's end.
    ///
    /// Pins: user32.DefWindowProcA, user32.GetMenuItemRect
    #[test]
    fn a_click_on_the_bar_then_on_an_item_chooses_it() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, bar, _) = window_with_menu();
        let file = crate::menu::get_sub_menu(bar, 0);
        let at = centre(window, bar, 0);
        post(window, &[WM_LBUTTONUP], at);
        steps(std::vec![
            std::boxed::Box::new(move || post(window, &[WM_MOUSEMOVE], centre(0, file, 0))),
            std::boxed::Box::new(move || {
                post(window, &[WM_LBUTTONDOWN, WM_LBUTTONUP], centre(0, file, 0))
            }),
        ]);
        let seen = press_bar(window, at);
        let lparam = at.x | at.y << 16;
        let mut expected = std::vec![
            (WM_SYSCOMMAND, SC_MOUSEMENU | HTMENU, lparam),
            (WM_ENTERMENULOOP, 0, 0),
            (WM_INITMENU, bar as u32, 0),
            mouse_select(0, 0x0010, bar),
            (WM_INITMENUPOPUP, file as u32, 0),
            mouse_select(201, 0, file),
        ];
        expected.extend(ending(&[file]));
        assert_eq!(seen, expected);
        let msg = next();
        assert_eq!((msg.message, msg.wparam), (WM_COMMAND, 201));
        let mut rect = Rect::default();
        // SAFETY: the test's own RECT.
        let shown = unsafe { get_menu_item_rect(0, file, 0, &mut rect) };
        assert_eq!(shown, 0, "a popup no longer shown");
    }

    /// A press outside the menus ends the loop, no command, and the press still reaches the
    /// window — dispatched once the end's messages are sent, the release following it in the
    /// queue; a second click on the open bar item does nothing, the popup staying open and the
    /// loop running on until EndMenu ends it, its end releasing the capture before the popup
    /// closes.
    #[test]
    fn a_press_outside_cancels_and_is_delivered_the_toggle_does_nothing() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, bar, _) = window_with_menu();
        let file = crate::menu::get_sub_menu(bar, 0);
        let at = centre(window, bar, 0);
        let outside = Point {
            x: at.x + 200,
            y: at.y + 150,
        };
        post(window, &[WM_LBUTTONUP], at);
        steps(std::vec![std::boxed::Box::new(move || {
            post(window, &[WM_LBUTTONDOWN, WM_LBUTTONUP], outside)
        })]);
        let seen = press_bar(window, at);
        let mut expected = ending(&[file]);
        expected.push((WM_LBUTTONDOWN, 0, 0));
        assert_eq!(&seen[5..], &expected[..]);
        assert_eq!(
            next().message,
            WM_LBUTTONUP,
            "the release left in the queue"
        );

        post(window, &[WM_LBUTTONUP], at);
        steps(std::vec![
            std::boxed::Box::new(move || { post(window, &[WM_LBUTTONDOWN, WM_LBUTTONUP], at) }),
            std::boxed::Box::new(|| {
                crate::menubar::end_menu();
            }),
        ]);
        let seen = press_bar(window, at);
        assert_eq!(
            &seen[5..],
            &ending_externally(&[file])[..],
            "the second click on the open bar item sent nothing"
        );
    }

    /// The grayed Open and the separator select but choose nothing; resting on Recent opens its
    /// popup at the show timer, nothing selected in it; First selects; moving back onto New selects
    /// it and the timer closes Recent's popup; a click on New chooses it.
    #[test]
    fn hovering_opens_and_closes_a_nested_popup() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, bar, _) = window_with_menu();
        let file = crate::menu::get_sub_menu(bar, 0);
        let recent = crate::menu::get_sub_menu(file, 3);
        let at = centre(window, bar, 0);
        let on = move |menu: usize, position: u32, messages: &'static [u32]| -> Step {
            std::boxed::Box::new(move || post(window, messages, centre(0, menu, position)))
        };
        post(window, &[WM_LBUTTONUP], at);
        steps(std::vec![
            on(file, 1, &[WM_MOUSEMOVE]),
            on(file, 1, &[WM_LBUTTONDOWN, WM_LBUTTONUP]),
            on(file, 2, &[WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP]),
            on(file, 3, &[WM_MOUSEMOVE]),
            std::boxed::Box::new(|| show_timer(0)),
            on(recent, 0, &[WM_MOUSEMOVE]),
            on(file, 0, &[WM_MOUSEMOVE]),
            std::boxed::Box::new(|| show_timer(0)),
            on(file, 0, &[WM_LBUTTONDOWN, WM_LBUTTONUP]),
        ]);
        let seen = press_bar(window, at);
        let mut expected = std::vec![
            mouse_select(202, 0x0001, file),
            // The separator selected unseen: no MF_HILITE on it.
            (WM_MENUSELECT, 0x8803 << 16, file as i32),
            mouse_select(3, 0x0010, file),
            (WM_INITMENUPOPUP, recent as u32, 3),
            mouse_select(205, 0, recent),
            mouse_select(201, 0, file),
            (WM_UNINITMENUPOPUP, recent as u32, 0),
        ];
        expected.extend(ending(&[file]));
        assert_eq!(&seen[5..], expected);
        assert_eq!(next().wparam, 201);
    }

    /// A press on View dragged onto File switches the popups — the old bar item selected again
    /// before the new one — back onto View, then onto Scientific, and the release there chooses
    /// it.
    #[test]
    fn a_drag_along_the_bar_into_a_popup_chooses() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, bar, view) = window_with_menu();
        let file = crate::menu::get_sub_menu(bar, 0);
        let (on_file, on_view) = (centre(window, bar, 0), centre(window, bar, 1));
        steps(std::vec![
            std::boxed::Box::new(move || post(window, &[WM_MOUSEMOVE], on_file)),
            std::boxed::Box::new(move || post(window, &[WM_MOUSEMOVE], on_view)),
            std::boxed::Box::new(move || {
                post(window, &[WM_MOUSEMOVE, WM_LBUTTONUP], centre(0, view, 1))
            }),
        ]);
        let seen = press_bar(window, on_view);
        let mut expected = std::vec![
            mouse_select(1, 0x0010, bar),
            (WM_INITMENUPOPUP, view as u32, 1),
            (WM_UNINITMENUPOPUP, view as u32, 0),
            mouse_select(1, 0x0010, bar),
            mouse_select(0, 0x0010, bar),
            (WM_INITMENUPOPUP, file as u32, 0),
            (WM_UNINITMENUPOPUP, file as u32, 0),
            mouse_select(0, 0x0010, bar),
            mouse_select(1, 0x0010, bar),
            (WM_INITMENUPOPUP, view as u32, 1),
            mouse_select(212, 0, view),
        ];
        expected.extend(ending(&[view]));
        assert_eq!(&seen[3..], expected);
        assert_eq!(next().wparam, 212);
    }

    /// The mouse moving along the bar with a popup open switches the popups: the old popup
    /// closed, the old bar item selected again, the new one selected, its popup opened; onto a
    /// bar item of its own (no popup) the popup closes; a click on it chooses it at once, its
    /// WM_COMMAND posted after the loop's end.
    #[test]
    fn moving_along_the_bar_switches_and_a_click_on_a_bar_item_chooses() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, bar, view) = window_with_menu();
        let file = crate::menu::get_sub_menu(bar, 0);
        // SAFETY: the test's own string.
        unsafe {
            crate::menu::append_menu_w(bar, 0, 220, wide_z("&Help").as_ptr());
        }
        let (on_file, on_view, on_help) = (
            centre(window, bar, 0),
            centre(window, bar, 1),
            centre(window, bar, 2),
        );
        post(window, &[WM_LBUTTONUP], on_file);
        steps(std::vec![
            std::boxed::Box::new(move || post(window, &[WM_MOUSEMOVE], on_view)),
            std::boxed::Box::new(move || post(window, &[WM_MOUSEMOVE], on_help)),
            std::boxed::Box::new(move || {
                post(window, &[WM_LBUTTONDOWN, WM_LBUTTONUP], on_help)
            }),
        ]);
        let seen = press_bar(window, on_file);
        let mut expected = std::vec![
            mouse_select(0, 0x0010, bar),
            (WM_INITMENUPOPUP, file as u32, 0),
            (WM_UNINITMENUPOPUP, file as u32, 0),
            mouse_select(0, 0x0010, bar),
            mouse_select(1, 0x0010, bar),
            (WM_INITMENUPOPUP, view as u32, 1),
            (WM_UNINITMENUPOPUP, view as u32, 0),
            mouse_select(1, 0x0010, bar),
            mouse_select(220, 0, bar),
        ];
        expected.extend(ending(&[]));
        assert_eq!(&seen[3..], expected);
        assert_eq!(next().wparam, 220);
    }

    /// TrackPopupMenu by the mouse: the right button chooses only with TPM_RIGHTBUTTON, the left
    /// always, TPM_RETURNCMD answering the command.
    ///
    /// Pins: user32.TrackPopupMenu
    #[test]
    fn a_tracked_popup_chooses_by_the_mouse() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, _, view) = window_with_menu();
        let click = |down: u32, up: u32| -> Step {
            std::boxed::Box::new(move || {
                post(window, &[WM_MOUSEMOVE, down, up], centre(0, view, 1))
            })
        };
        steps(std::vec![click(WM_RBUTTONDOWN, WM_RBUTTONUP)]);
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
        assert_eq!(track_popup_menu(view, flags, 10, 10, 0, window, 0), 212);
        steps(std::vec![
            click(WM_RBUTTONDOWN, WM_RBUTTONUP),
            click(WM_LBUTTONDOWN, WM_LBUTTONUP),
        ]);
        assert_eq!(
            track_popup_menu(view, TPM_RETURNCMD, 10, 10, 0, window, 0),
            212
        );
        assert!(IDLE.with(|idle| idle.borrow().is_empty()));
    }

    /// The mouse's messages, client and non-client; the wheel is not the loop's.
    #[test]
    fn the_loop_serves_the_buttons_and_moves() {
        assert!(is_mouse(WM_MOUSEMOVE) && is_mouse(WM_MBUTTONDBLCLK));
        assert!(is_mouse(WM_NCMOUSEMOVE) && is_mouse(WM_NCLBUTTONDOWN));
        assert!(!is_mouse(0x020A) && !is_mouse(0x00A9 + 1) && !is_mouse(0x009F));
        assert_eq!(point_of(0xFFFE_0010u32 as i32), Point { x: 16, y: -2 });
    }
}
