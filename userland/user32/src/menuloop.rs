//! The menu loop: the loop the default window procedure runs over a window's menu bar, and the
//! same loop over a popup of its own for TrackPopupMenu and TrackPopupMenuEx; WM_CANCELMODE's end
//! of it. Its keyboard half is [`crate::menukeys`]'.
//!
//! Windows 2000 runs the menu loop in win32k (xxxMNLoop), which sends the owner its menu messages
//! by calling back into user mode; F2K's win32k calls no user-mode code, so the loop runs here,
//! modal on the calling thread as the dialog manager's is: it reads the thread's queue through
//! GetMessage, handles the keys itself (TranslateMessage making their characters) and dispatches
//! every other message.
//!
//! The loop, as the public documentation gives it (the menus fixture's capture decides the order
//! once it is taken):
//! - entered: the owner takes the mouse capture, then WM_ENTERMENULOOP (FALSE) and WM_INITMENU (the
//!   bar) to the owner;
//! - Alt or F10 alone selects the bar's first item; Alt with a letter (SC_KEYMENU's character)
//!   selects the bar item whose mnemonic it is and opens its popup;
//! - a selection sends WM_MENUSELECT (the item's id, or its position for a popup; its flags with
//!   MF_HILITE, and MF_POPUP for a popup; the menu); a popup opened sends WM_INITMENUPOPUP (its
//!   position in its parent) before it shows, its first item then selected; a popup closed sends
//!   WM_UNINITMENUPOPUP;
//! - Left and Right move along the bar (the open popup following) and in and out of nested popups;
//!   Up and Down move in a popup, past separators, wrapping, and open the bar item's popup; a
//!   letter selects the item whose mnemonic it is, carrying it out (or opening its popup) — a
//!   letter no item has sends WM_MENUCHAR, whose answer is followed (MNC_IGNORE beeps);
//! - Enter carries the selected item out, or opens its popup; on a grayed or disabled popup item it
//!   ends the loop, nothing carried out (menus `keychar`), on such a bar item it does nothing (an
//!   assumption); Enter, Esc and the arrows make no character (no WM_MENUCHAR);
//! - Esc closes the innermost popup, and at the bar ends the loop; Alt or F10 again ends it, and so
//!   does EndMenu;
//! - the end: the capture released (the owner's WM_CAPTURECHANGED, lParam NULL) and the popups
//!   closed (innermost first), in the order [`crate::menuend`] gives — the capture first when the
//!   loop was ended from outside (EndMenu) or is TrackPopupMenu's, after the popups when it ended
//!   on its own; then WM_MENUSELECT with 0xFFFF and no menu (the documented "menu closed"),
//!   WM_EXITMENULOOP (FALSE); a command chosen is then posted to the owner as WM_COMMAND (its id,
//!   lParam 0).
//! - The loop sends WM_ENTERIDLE (MSGF_MENU, the innermost popup's window) each time the queue runs
//!   dry after a message.
//!
//! The mouse's messages reach the loop as the capture's (client messages to the owner, their
//! screen point in the message's `pt`); [`crate::menumouse`] serves them.

use core::sync::atomic::Ordering;

use rtl::gdi::Rect;
use rtl::menu::{MenuItemAnswer, MF_POPUP};
use rtl::nonclient::MENU;
use rtl::user::{
    Msg,
    WM_CHAR,
    WM_COMMAND,
    WM_ENTERIDLE,
    WM_ENTERMENULOOP,
    WM_INITMENU,
    WM_INITMENUPOPUP,
    WM_KEYDOWN,
    WM_KEYUP,
    WM_MENUSELECT,
    WM_SYSCHAR,
    WM_SYSKEYDOWN,
    WM_SYSKEYUP,
    WM_TIMER,
    WM_UNINITMENUPOPUP,
    WS_CHILD,
};
use rtl::window::{SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW};

use crate::imports::{self, Creation};
use crate::menubar::*;
use crate::menukeys::LOOP_KEYS;
use crate::nonclient::Framed;
use crate::{message, window};

/// TrackPopupMenu's flags (winuser.h's TPM_*): the right button choosing too, the popup's
/// alignment on its point, and the command answered rather than posted.
pub const TPM_RIGHTBUTTON: u32 = 0x0002;
pub const TPM_CENTERALIGN: u32 = 0x0004;
pub const TPM_RIGHTALIGN: u32 = 0x0008;
pub const TPM_VCENTERALIGN: u32 = 0x0010;
pub const TPM_BOTTOMALIGN: u32 = 0x0020;
pub const TPM_RETURNCMD: u32 = 0x0100;

/// WM_ENTERIDLE's MSGF_MENU.
pub(crate) const MSGF_MENU: u32 = 2;
/// WM_MENUSELECT's flags: the item highlighted, and selected by the mouse (Windows 2000's
/// xxxSendMenuSelect adds MF_MOUSESELECT while the mouse moves the menu, its MOUSEHOLD state).
pub(crate) const MF_HILITE: u32 = 0x0080;
pub(crate) const MF_MOUSESELECT: u32 = 0x8000;

/// SetWindowPos's flags the popups are shown with, and HWND_TOPMOST.
pub(crate) const HWND_TOPMOST: usize = usize::MAX;

/// The levels a loop opens at most: the bar's popup and three nested ones.
pub(crate) const LEVELS: usize = 4;

// --- The loop ------------------------------------------------------------------------------------

/// An open popup: its menu, its window, its selected item, and the item of the menu above it (the
/// bar's, or the popup's one level up) that opened it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Level {
    pub(crate) menu: usize,
    pub(crate) window: usize,
    pub(crate) selected: Option<u32>,
    pub(crate) from: u32,
}

/// How a loop ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    /// Not yet.
    Running,
    /// Without a command.
    Cancelled,
    /// With the command of this id.
    Command(u32),
}

/// A menu loop's state: the loop of a window's bar, or a popup's TrackPopupMenu runs (`bar` 0,
/// the popup its first level, which closing ends the loop).
pub(crate) struct Tracker {
    pub(crate) owner: usize,
    pub(crate) bar: usize,
    /// The bar's selected item.
    pub(crate) bar_selected: Option<u32>,
    /// The popups open, the bar's first.
    pub(crate) levels: [Level; LEVELS],
    pub(crate) depth: usize,
    pub(crate) end: End,
    /// The mouse moves the menu (Windows 2000's MOUSEHOLD, KEYBDHOLD for the keys): its
    /// selections carry MF_MOUSESELECT, a popup it opens has nothing selected.
    pub(crate) mouse: bool,
    /// The right button chooses too (TrackPopupMenu's TPM_RIGHTBUTTON).
    pub(crate) right_chooses: bool,
    /// A choosing button is down.
    pub(crate) pressed: bool,
    /// The loop was ended from outside (EndMenu, WM_CANCELMODE): its end releases the capture
    /// before the popups close ([`crate::menuend`]).
    pub(crate) ended_externally: bool,
    /// TrackPopupMenu's loop over a popup of its own: its end releases the capture before the
    /// popup closes ([`crate::menuend`]).
    pub(crate) capture_first: bool,
    /// The press outside the menus that ended the loop, dispatched to the window under it once
    /// the end's messages are sent ([`crate::menumouse`]).
    pub(crate) deliver: Option<Msg>,
    /// The level whose popup the menu show timer settles when it comes due
    /// ([`crate::menumouse::MENU_TIMER`]).
    pub(crate) pending: Option<usize>,
    /// A popup was opened from the bar: the mouse moving along the bar opens each item's.
    pub(crate) dropped: bool,
    /// The loop is the system menu's ([`crate::sysmenu`]): its selections carry MF_SYSMENU, its
    /// commands are posted as WM_SYSCOMMAND.
    pub(crate) system: Option<SystemLoop>,
}

/// What a system menu's loop knows of how it began.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SystemLoop {
    /// The system menu's box on the screen, when a press on it opened the loop (a second press on
    /// it within the double-click time closes the window, a later one the menu); none for the
    /// keyboard's loop or the caption's context menu.
    pub(crate) icon: Option<Rect>,
    /// The opening press's time (GetMessageTime's).
    pub(crate) pressed: u32,
    /// Opened as TrackPopupMenu opens a popup (the caption's context menu): WM_ENTERMENULOOP and
    /// WM_EXITMENULOOP carry TRUE.
    pub(crate) tracked: bool,
}

/// WM_MENUSELECT's flag for an item of the system menu.
pub(crate) const MF_SYSMENU: u32 = 0x2000;

/// The selection message's word for an item: its id (its position for a popup) and its flags,
/// with MF_MOUSESELECT when the mouse selected it.
pub(crate) fn select_word(answer: &MenuItemAnswer, position: u32, mouse: bool) -> u32 {
    let mouse = if mouse { MF_MOUSESELECT } else { 0 };
    // A separator is selected unseen: it carries no MF_HILITE.
    let hilite = if is_separator(answer) { 0 } else { MF_HILITE };
    let flags = (answer.item_type | answer.state) & 0x0F7F | hilite | mouse;
    if answer.submenu != 0 {
        (position & 0xFFFF) | (flags | MF_POPUP) << 16
    } else {
        (answer.id & 0xFFFF) | flags << 16
    }
}

impl Tracker {
    /// The loop of `owner` over the bar `bar` (0: a popup of TrackPopupMenu's), nothing selected.
    pub(crate) fn new(owner: usize, bar: usize) -> Self {
        Tracker {
            owner,
            bar,
            bar_selected: None,
            levels: [Level::default(); LEVELS],
            depth: 0,
            end: End::Running,
            mouse: false,
            right_chooses: false,
            pressed: false,
            ended_externally: false,
            capture_first: false,
            deliver: None,
            pending: None,
            dropped: false,
            system: None,
        }
    }

    /// The menu the keys move in: the innermost popup's, or the bar.
    pub(crate) fn current(&self) -> usize {
        if self.depth == 0 {
            self.bar
        } else {
            self.levels[self.depth - 1].menu
        }
    }

    /// The selection message's word for an item ([`select_word`]), with MF_SYSMENU in the system
    /// menu's loop.
    fn word(&self, answer: &MenuItemAnswer, position: u32) -> u32 {
        let system = if self.system.is_some() { MF_SYSMENU } else { 0 };
        select_word(answer, position, self.mouse) | system << 16
    }

    /// Whether the loop tracks a popup of its own (TrackPopupMenu's), not a bar.
    pub(crate) fn tracks_popup(&self) -> bool {
        self.bar == 0
    }

    /// The bar's selection published for its drawing, and the bar redrawn (no bar: nothing).
    pub(crate) fn show_bar(&self) {
        if self.tracks_popup() {
            return;
        }
        BAR_SELECTED.store(self.bar_selected.unwrap_or(u32::MAX), Ordering::Release);
        BAR_OPEN.store((self.depth > 0) as u32, Ordering::Release);
        redraw_bar(self.owner);
    }

    /// The bar item `index` selected: WM_MENUSELECT, the bar redrawn; nothing when it is selected
    /// already (menus `keychar`: Alt then F, File's mnemonic, selects File once).
    pub(crate) fn select_bar(&mut self, index: u32) {
        if self.bar_selected == Some(index) {
            return;
        }
        self.reselect_bar(index);
    }

    /// The bar item `index` selected, WM_MENUSELECT sent even when it was already (a popup closed
    /// back onto it: menus `keyesc`).
    pub(crate) fn reselect_bar(&mut self, index: u32) {
        self.bar_selected = Some(index);
        self.show_bar();
        if let Some(answer) = item(self.bar, index) {
            let _ = message::send(
                self.owner,
                WM_MENUSELECT,
                self.word(&answer, index),
                self.bar as i32,
            );
        }
    }

    /// The item `index` of the innermost popup selected: WM_MENUSELECT, the popup redrawn.
    pub(crate) fn select_item(&mut self, index: u32) {
        self.select_at(self.depth - 1, Some(index));
    }

    /// The item `index` of the popup at `level` selected (none: nothing selected): WM_MENUSELECT,
    /// the popup redrawn. A separator is selected unseen (it draws no highlight), as Windows 2000
    /// selects it under the mouse. With nothing selected the message names the menu, item 0 and no
    /// flags (inferred from xxxSendMenuSelect's MFMWFP_NOITEM).
    pub(crate) fn select_at(&mut self, level: usize, index: Option<u32>) {
        let level = &mut self.levels[level];
        level.selected = index;
        let (menu, popup) = (level.menu, level.window);
        window::set_window_long_w(popup, EXTRA_SELECTED, index.map_or(-1, |i| i as i32));
        redraw_popup(popup);
        let word = match index {
            Some(index) => match item(menu, index) {
                Some(answer) => self.word(&answer, index),
                None => return,
            },
            None => 0,
        };
        let _ = message::send(self.owner, WM_MENUSELECT, word, menu as i32);
    }

    /// The popup the selected item of the current menu opens, opened under the bar item or beside
    /// the popup item: WM_INITMENUPOPUP, its window shown, its first item selected unless the mouse
    /// opened it (Windows 2000's xxxMNOpenHierarchy selects it for the keyboard only). Nothing for
    /// an item opening none.
    pub(crate) fn open(&mut self) {
        if self.depth >= LEVELS {
            return;
        }
        let (parent, position) = if self.depth == 0 {
            (self.bar, self.bar_selected)
        } else {
            let level = self.levels[self.depth - 1];
            (level.menu, level.selected)
        };
        let Some(position) = position else {
            return;
        };
        let Some(answer) = item(parent, position) else {
            return;
        };
        if answer.submenu == 0 {
            return;
        }
        let menu = answer.submenu as usize;
        let _ = message::send(
            self.owner,
            WM_INITMENUPOPUP,
            menu as u32,
            (position & 0xFFFF) as i32,
        );

        // Its place: under the bar item, or beside the popup item.
        let anchor = if self.depth == 0 {
            Framed::of(self.owner).and_then(|framed| {
                let bar = framed.frame().menu_bar(framed.rect)?;
                with_menu_dc(|dc| bar_item(dc, self.bar, bar, position))
                    .flatten()
                    .map(|rect| (rect.left, bar.top + MENU - 1))
            })
        } else {
            let level = self.levels[self.depth - 1];
            shown_item_rect(level.window, position).and_then(|rect| {
                let info = window::window_info(level.window).ok()?;
                Some((
                    info.window.right - rtl::nonclient::DLG_FRAME,
                    rect.top - rtl::nonclient::DLG_FRAME,
                ))
            })
        };
        let (x, y) = anchor.unwrap_or((0, 0));
        self.dropped |= self.depth == 0;
        if self.show(menu, x, y, 0) {
            self.levels[self.depth - 1].from = position;
            if self.mouse {
                return;
            }
            if let Some(first) = self.next_item(None, true) {
                self.select_item(first);
            }
        }
    }

    /// The popup window of `menu` made and shown, its corner at (`x`, `y`) as `align` (TPM_*'s
    /// alignment) places it, kept on the screen: the innermost level. False when it could not be
    /// made.
    pub(crate) fn show(&mut self, menu: usize, x: i32, y: i32, align: u32) -> bool {
        let Some((cx, cy)) = with_menu_dc(|dc| popup_size(dc, menu)) else {
            return false;
        };
        let frame = rtl::nonclient::Frame::of_styles(POPUP_STYLE, POPUP_EX_STYLE, false);
        let outer = frame.window(Rect {
            left: 0,
            top: 0,
            right: cx,
            bottom: cy,
        });
        let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
        let x = match align & (TPM_CENTERALIGN | TPM_RIGHTALIGN) {
            TPM_CENTERALIGN => x - width / 2,
            TPM_RIGHTALIGN => x - width,
            _ => x,
        };
        let y = match align & (TPM_VCENTERALIGN | TPM_BOTTOMALIGN) {
            TPM_VCENTERALIGN => y - height / 2,
            TPM_BOTTOMALIGN => y - height,
            _ => y,
        };
        let screen_width = crate::display::get_system_metrics(0);
        let screen_height = crate::display::get_system_metrics(1);
        let x = x.min(screen_width - width).max(0);
        let y = y.min(screen_height - height).max(0);
        let popup = window::create(&Creation {
            ex_style: POPUP_EX_STYLE,
            class: usize::from(MENU_CLASS_ATOM),
            name: 0,
            style: POPUP_STYLE,
            x,
            y,
            cx: width,
            cy: height,
            parent: self.owner,
            menu: 0,
            instance: crate::class::USER32_MODULE,
            param: 0,
            version: window::EXPECTED_VERSION,
        });
        if popup == 0 {
            return false;
        }
        window::set_window_long_w(popup, EXTRA_MENU, menu as i32);
        window::set_window_long_w(popup, EXTRA_SELECTED, -1);
        self.levels[self.depth] = Level {
            menu,
            window: popup,
            selected: None,
            from: 0,
        };
        SHOWN[self.depth].store(popup as u32, Ordering::Release);
        self.depth += 1;
        if self.depth == 1 {
            self.show_bar();
        }
        window::set_window_pos(
            popup,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        true
    }

    /// The innermost popup closed: its window destroyed, WM_UNINITMENUPOPUP.
    pub(crate) fn close(&mut self) {
        if self.depth == 0 {
            return;
        }
        self.depth -= 1;
        if self.pending.is_some_and(|pending| pending >= self.depth) {
            self.pending = None;
        }
        SHOWN[self.depth].store(0, Ordering::Release);
        let level = self.levels[self.depth];
        window::destroy_window(level.window);
        let _ = message::send(self.owner, WM_UNINITMENUPOPUP, level.menu as u32, 0);
        if self.depth == 0 {
            if self.tracks_popup() && self.end == End::Running {
                self.end = End::Cancelled;
            }
            self.show_bar();
        }
    }

    /// The item after (`forward`) or before `from` in the innermost popup, past separators,
    /// wrapping; the first (or last) for none.
    pub(crate) fn next_item(&self, from: Option<u32>, forward: bool) -> Option<u32> {
        let menu = self.current();
        let total = count(menu);
        if total == 0 {
            return None;
        }
        let mut at = from;
        for _ in 0..total {
            let next = match (at, forward) {
                (None, true) => 0,
                (None, false) => total - 1,
                (Some(i), true) => (i + 1) % total,
                (Some(i), false) => (i + total - 1) % total,
            };
            if item(menu, next).is_some_and(|answer| !is_separator(&answer)) {
                return Some(next);
            }
            at = Some(next);
        }
        None
    }

    /// The item `index` of the current menu selected.
    pub(crate) fn select(&mut self, index: u32) {
        if self.depth == 0 {
            self.select_bar(index);
        } else {
            self.select_item(index);
        }
    }

    /// The loop run to its end (a command chosen, cancelled, EndMenu, WM_QUIT), the end's
    /// messages sent ([`Tracker::finish`]); the WM_QUIT's exit code the loop read, if one, for
    /// the caller to post again. The press outside the menus that ended the loop, if one, is
    /// dispatched to the window under it after the end's messages.
    pub(crate) fn run(&mut self) -> Option<u32> {
        let mut idle_sent = false;
        let mut quit = None;
        while self.end == End::Running {
            if END_MENU.swap(0, Ordering::AcqRel) != 0 {
                self.end = End::Cancelled;
                self.ended_externally = true;
                break;
            }
            // Once each time the queue runs dry after a message (Windows 2000's xxxMNLoop sends it
            // before each wait): one message arriving at a time gets its own.
            if !idle_sent && !message::queue_holds_message() {
                idle_sent = true;
                let popup = match self.depth {
                    0 => 0,
                    depth => self.levels[depth - 1].window,
                };
                let _ = message::send(self.owner, WM_ENTERIDLE, MSGF_MENU, popup as i32);
                continue;
            }
            let mut msg = Msg::default();
            let read = message::next_message(&mut msg);
            idle_sent = false;
            match read {
                None => self.end = End::Cancelled,
                Some(false) => {
                    quit = Some(msg.wparam);
                    self.end = End::Cancelled;
                }
                Some(true) => match msg.message {
                    WM_KEYDOWN | WM_SYSKEYDOWN => {
                        // The keys the loop moves on make no character: Enter and Esc send no
                        // WM_MENUCHAR (menus `keyesc`, `keychar`).
                        if !LOOP_KEYS.contains(&msg.wparam) {
                            message::translate(&msg);
                        }
                        self.mouse = false;
                        self.key(msg.wparam);
                        self.dropped &= self.depth > 0;
                    }
                    WM_CHAR | WM_SYSCHAR => self.character(msg.wparam as u16),
                    WM_KEYUP | WM_SYSKEYUP => {}
                    WM_TIMER if self.is_show_timer(&msg) => self.settle(msg.hwnd as usize),
                    message if crate::menumouse::is_mouse(message) => self.mouse_message(&msg),
                    _ => {
                        message::dispatch(&msg, false);
                    }
                },
            }
        }
        self.finish();
        if let Some(msg) = self.deliver.take() {
            message::dispatch(&msg, false);
        }
        quit
    }
}

/// The loop of `owner`'s menu bar begun: the owner takes the capture, then WM_ENTERMENULOOP
/// (FALSE) and WM_INITMENU (the bar). None for a window without a menu bar (or a child window's),
/// or while another loop runs in the process.
pub(crate) fn begin_bar_loop(owner: usize) -> Option<Tracker> {
    let framed = Framed::of(owner)?;
    if framed.menu == 0 || framed.style & WS_CHILD != 0 || count(framed.menu) == 0 {
        return None;
    }
    if !begin_loop(owner) {
        return None;
    }
    END_MENU.store(0, Ordering::Release);
    crate::mouse::set_capture(owner);
    let _ = message::send(owner, WM_ENTERMENULOOP, 0, 0);
    let _ = message::send(owner, WM_INITMENU, framed.menu as u32, 0);
    Some(Tracker::new(owner, framed.menu))
}

impl Tracker {
    /// A bar's loop run to its end ([`Tracker::run`]): the command chosen posted to the owner as
    /// WM_COMMAND, the WM_QUIT the loop read posted again.
    pub(crate) fn run_bar_loop(&mut self) {
        let quit = self.run();
        if let End::Command(id) = self.end {
            let _ = imports::post_message(self.owner, WM_COMMAND, id & 0xFFFF, 0);
        }
        if let Some(code) = quit {
            message::post_quit_message(code as i32);
        }
    }
}

/// WM_CANCELMODE's menu side, the default procedure's: the menu loop `window` owns ended, as
/// EndMenu ends it (the loop of another window, or none, left alone).
pub fn cancel_mode(window: usize) {
    if window != 0 && loop_owner() == window {
        end_menu();
    }
}

/// TrackPopupMenu: the popup `menu` shown at (`x`, `y`) for `owner`, and its menu loop run to its
/// end on the calling thread, as the menus fixture's `track` capture shows Windows 2000's: the
/// owner gets WM_ENTERMENULOOP (TRUE), WM_INITMENU and WM_INITMENUPOPUP (the popup, index 0),
/// nothing selected until a key or the mouse moves; the end releases the capture
/// (WM_CAPTURECHANGED) and closes it (WM_UNINITMENUPOPUP), sends the menu-closed WM_MENUSELECT
/// and WM_EXITMENULOOP (TRUE). With TPM_RETURNCMD the command chosen
/// is answered (0 for none); without it, the command is posted to the owner as WM_COMMAND and TRUE
/// answered. FALSE with ERROR_INVALID_MENU_HANDLE or ERROR_INVALID_WINDOW_HANDLE, no message sent,
/// or while another menu loop runs in the process. The keys, the mouse ([`crate::menumouse`]: the
/// left button chooses, the right too with TPM_RIGHTBUTTON, a press outside the menus cancels) and
/// WM_CANCELMODE (or EndMenu) end it. `reserved` and the rectangle are unread, as Windows 2000's
/// are.
#[unsafe(export_name = "f2k_export_TrackPopupMenu")]
pub extern "system" fn track_popup_menu(
    menu: usize,
    flags: u32,
    x: i32,
    y: i32,
    _reserved: i32,
    owner: usize,
    _rect: usize,
) -> i32 {
    track_popup(menu, flags, x, y, owner)
}

/// TrackPopupMenuEx: TrackPopupMenu's; the TPMPARAMS' rectangle to keep clear is not read.
#[unsafe(export_name = "f2k_export_TrackPopupMenuEx")]
pub extern "system" fn track_popup_menu_ex(
    menu: usize,
    flags: u32,
    x: i32,
    y: i32,
    owner: usize,
    _params: usize,
) -> i32 {
    track_popup(menu, flags, x, y, owner)
}

/// TrackPopupMenu's core.
fn track_popup(menu: usize, flags: u32, x: i32, y: i32, owner: usize) -> i32 {
    if crate::menu::is_menu(menu) == 0 {
        return 0;
    }
    if !window::is_window_alive(owner) {
        return crate::failed(crate::ERROR_INVALID_WINDOW_HANDLE).unwrap_or(0);
    }
    if !begin_loop(owner) {
        return 0;
    }
    END_MENU.store(0, Ordering::Release);
    let mut tracker = Tracker::new(owner, 0);
    tracker.capture_first = true;
    tracker.right_chooses = flags & TPM_RIGHTBUTTON != 0;
    crate::mouse::set_capture(owner);
    let _ = message::send(owner, WM_ENTERMENULOOP, 1, 0);
    let _ = message::send(owner, WM_INITMENU, menu as u32, 0);
    let _ = message::send(owner, WM_INITMENUPOPUP, menu as u32, 0);
    if !tracker.show(menu, x, y, flags) {
        tracker.end = End::Cancelled;
    }
    let quit = tracker.run();
    if let Some(code) = quit {
        message::post_quit_message(code as i32);
    }
    match tracker.end {
        End::Command(id) if flags & TPM_RETURNCMD != 0 => id as i32,
        End::Command(id) => {
            let _ = imports::post_message(owner, WM_COMMAND, id & 0xFFFF, 0);
            1
        }
        _ => (flags & TPM_RETURNCMD == 0) as i32,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use core::cell::RefCell;

    use rtl::testing::wide_z;
    use rtl::user::{
        VK_DOWN,
        VK_RETURN,
        WM_CANCELMODE,
        WM_CAPTURECHANGED,
        WM_EXITMENULOOP,
        WM_LBUTTONDOWN,
        WM_LBUTTONUP,
    };

    use super::*;
    use crate::class::{register_class_a, WndClass, SYSTEM_CLASSES_WANTED};
    use crate::imports::host::procedure;
    use crate::menu::{append_menu_w, create_menu, create_popup_menu};
    use crate::window::create_window_ex_a;

    /// The menu loops' tests, one at a time: a process runs one loop at once ([`OWNER`]), and the
    /// tests' threads share the process.
    pub(crate) static LOOPS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A step a test takes when the loop goes idle.
    pub(crate) type Step = std::boxed::Box<dyn FnOnce()>;

    std::thread_local! {
        pub(crate) static SEEN: RefCell<std::vec::Vec<(u32, u32, i32)>> = const { RefCell::new(std::vec::Vec::new()) };
        /// The steps taken, one each time the loop sends WM_ENTERIDLE.
        pub(crate) static IDLE: RefCell<std::collections::VecDeque<Step>> = RefCell::new(std::collections::VecDeque::new());
    }

    /// A procedure recording the menu messages, every message handed on to DefWindowProc; each
    /// WM_ENTERIDLE takes the next of [`IDLE`]'s steps.
    pub(crate) fn recorder(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        if message == WM_ENTERIDLE {
            if let Some(step) = IDLE.with(|steps| steps.borrow_mut().pop_front()) {
                step();
            }
        }
        if matches!(
            message,
            rtl::user::WM_SYSCOMMAND
                | WM_CAPTURECHANGED
                | WM_ENTERMENULOOP
                | WM_EXITMENULOOP
                | WM_INITMENU
                | WM_INITMENUPOPUP
                | WM_UNINITMENUPOPUP
                | WM_MENUSELECT
                | WM_COMMAND
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
        ) {
            SEEN.with(|seen| seen.borrow_mut().push((message, wparam, lparam)));
        }
        crate::message::def_window_proc_a(window as usize, message, wparam, lparam)
    }

    /// A bar of "&File" and "&View" (the menus fixture's menu 200 but Help), File's popup holding
    /// "&New" (201), "&Open" (202, grayed), a separator, "&Recent" (a popup of "First", 205) and
    /// "E&xit" (203), View's "&Standard" (211) and "S&cientific" (212); and a shown window holding
    /// it: the window, the bar, View's popup.
    pub(crate) fn window_with_menu() -> (usize, usize, usize) {
        SYSTEM_CLASSES_WANTED.with(|wanted| wanted.set(true));
        let bar = create_menu();
        let file = create_popup_menu();
        let recent = create_popup_menu();
        let view = create_popup_menu();
        // SAFETY: the test's own strings.
        unsafe {
            append_menu_w(file, 0, 201, wide_z("&New").as_ptr());
            append_menu_w(file, rtl::menu::MF_GRAYED, 202, wide_z("&Open").as_ptr());
            append_menu_w(file, rtl::menu::MFT_SEPARATOR, 0, core::ptr::null());
            append_menu_w(recent, 0, 205, wide_z("First").as_ptr());
            append_menu_w(file, MF_POPUP, recent, wide_z("&Recent").as_ptr());
            append_menu_w(file, 0, 203, wide_z("E&xit").as_ptr());
            append_menu_w(view, 0, 211, wide_z("&Standard").as_ptr());
            append_menu_w(view, 0, 212, wide_z("S&cientific").as_ptr());
            append_menu_w(bar, MF_POPUP, file, wide_z("&File").as_ptr());
            append_menu_w(bar, MF_POPUP, view, wide_z("&View").as_ptr());
        }
        let class = WndClass {
            wnd_proc: procedure(recorder) as usize,
            class_name: c"F2KMenuLoop".as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the test's own, and its name.
        let window = unsafe {
            register_class_a(&class);
            create_window_ex_a(
                0,
                c"F2KMenuLoop".as_ptr().cast(),
                core::ptr::null(),
                0x10CF_0000,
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
        crate::menu::set_menu(window, bar);
        (window, bar, view)
    }

    /// TrackPopupMenu: the track section's messages for a menu ended by WM_CANCELMODE (posted
    /// here, the default procedure ending the loop), and Down and Enter choosing the first item,
    /// TPM_RETURNCMD answering it, its absence posting it.
    ///
    /// Pins: user32.TrackPopupMenu, user32.TrackPopupMenuEx
    #[test]
    fn tracked_popups_end_as_the_capture() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, _, view) = window_with_menu();
        let _ = imports::post_message(window, WM_CANCELMODE, 0, 0);
        SEEN.with(|seen| seen.borrow_mut().clear());
        assert_eq!(
            track_popup_menu(view, TPM_RETURNCMD, 10, 10, 0, window, 0),
            0
        );
        let seen = SEEN.with(|seen| seen.take());
        // TrackPopupMenu's end releases the capture before its popup closes.
        assert_eq!(
            seen,
            [
                (WM_ENTERMENULOOP, 1, 0),
                (WM_INITMENU, view as u32, 0),
                (WM_INITMENUPOPUP, view as u32, 0),
                (WM_CAPTURECHANGED, 0, 0),
                (WM_UNINITMENUPOPUP, view as u32, 0),
                (WM_MENUSELECT, 0xFFFF << 16, 0),
                (WM_EXITMENULOOP, 1, 0),
            ]
        );
        assert_eq!(loop_owner(), 0);

        for vk in [VK_DOWN, VK_RETURN] {
            let _ = imports::post_message(window, WM_KEYDOWN, vk, 0);
        }
        assert_eq!(
            track_popup_menu_ex(view, TPM_RETURNCMD, 10, 10, window, 0),
            211
        );
        for vk in [VK_DOWN, VK_DOWN, VK_RETURN] {
            let _ = imports::post_message(window, WM_KEYDOWN, vk, 0);
        }
        assert_eq!(track_popup_menu(view, 0, 10, 10, 0, window, 0), 1);
        let mut msg = Msg::default();
        assert_eq!(crate::message::next_message(&mut msg), Some(true));
        assert_eq!((msg.message, msg.wparam), (WM_COMMAND, 212));

        assert_eq!(track_popup_menu(0, TPM_RETURNCMD, 10, 10, 0, window, 0), 0);
        assert_eq!(
            crate::imports::host::LAST_ERROR.with(|error| error.get()),
            rtl::winerror::ERROR_INVALID_MENU_HANDLE
        );
        assert_eq!(track_popup_menu(view, TPM_RETURNCMD, 10, 10, 0, 0, 0), 0);
        assert_eq!(
            crate::imports::host::LAST_ERROR.with(|error| error.get()),
            crate::ERROR_INVALID_WINDOW_HANDLE
        );
    }
}
