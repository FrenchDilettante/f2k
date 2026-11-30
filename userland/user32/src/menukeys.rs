//! The menu loop's keyboard half ([`crate::menuloop`]): the keys and characters it acts on, and
//! the loop the default window procedure runs for WM_SYSCOMMAND's SC_KEYMENU.

use core::sync::atomic::Ordering;

use rtl::menu::{MenuItemAnswer, MF_POPUP};
use rtl::user::{
    VK_DOWN,
    VK_ESCAPE,
    VK_F10,
    VK_LEFT,
    VK_MENU,
    VK_RETURN,
    VK_RIGHT,
    VK_UP,
    WM_COMMAND,
    WM_ENTERMENULOOP,
    WM_INITMENU,
    WM_MENUCHAR,
    WS_CHILD,
};

use crate::imports;
use crate::menubar::*;
use crate::menuloop::*;
use crate::message;
use crate::nonclient::Framed;

/// WM_MENUCHAR's answers (its high word).
const MNC_CLOSE: u32 = 1;
const MNC_EXECUTE: u32 = 2;
const MNC_SELECT: u32 = 3;

/// The item's mnemonic, lowercase: the character after its first lone `&`.
pub(crate) fn mnemonic(item: &MenuItemAnswer) -> Option<u16> {
    let (label, _) = parts(item);
    let mut at = 0;
    while at + 1 < label.len() {
        if label[at] == u16::from(b'&') {
            if label[at + 1] != u16::from(b'&') {
                return Some(lower(label[at + 1]));
            }
            at += 1;
        }
        at += 1;
    }
    None
}

/// `unit` in lowercase, as CharLowerW lowers it: a mnemonic is matched by the user's locale's
/// case mapping (LCMapStringW's, [`rtl::cp1252::map_case`]), not by NT's upcase rule.
pub(crate) fn lower(unit: u16) -> u16 {
    rtl::cp1252::map_case(unit, false)
}

/// The keys the menu loop acts on itself ([`Tracker::key`]).
pub(crate) const LOOP_KEYS: [u32; 8] = [
    VK_ESCAPE, VK_RETURN, VK_LEFT, VK_UP, VK_RIGHT, VK_DOWN, VK_MENU, VK_F10,
];

impl Tracker {
    /// The bar's selection moved one item along (`forward`) or back, wrapping; the popup that was
    /// open closed, the new item's opened.
    pub(crate) fn move_bar(&mut self, forward: bool) {
        let total = count(self.bar);
        if total == 0 || self.tracks_popup() {
            return;
        }
        let was_open = self.depth > 0;
        while self.depth > 0 {
            self.close();
        }
        let current = self.bar_selected.unwrap_or(0);
        let next = if forward {
            (current + 1) % total
        } else {
            (current + total - 1) % total
        };
        self.select_bar(next);
        if was_open {
            self.open();
        }
    }

    /// The selected item of the current menu carried out: its popup opened, or its command the
    /// loop's end; a dimmed popup item ends the loop with no command (menus `keychar`: Enter on the
    /// grayed Open ends it), a dimmed bar item stays selected (an assumption).
    pub(crate) fn choose(&mut self) {
        let (menu, selected) = if self.depth == 0 {
            (self.bar, self.bar_selected)
        } else {
            let level = self.levels[self.depth - 1];
            (level.menu, level.selected)
        };
        let Some(answer) = selected.and_then(|index| item(menu, index)) else {
            return;
        };
        if answer.submenu != 0 {
            self.open();
        } else if is_separator(&answer) {
            // Nothing to carry out.
        } else if !is_dimmed(&answer) {
            self.end = End::Command(answer.id);
        } else if self.depth > 0 {
            self.end = End::Cancelled;
        }
    }

    /// A key pressed.
    pub(crate) fn key(&mut self, vk: u32) {
        match vk {
            VK_ESCAPE => {
                if self.depth > 0 {
                    self.close();
                    if self.depth == 0 && !self.tracks_popup() {
                        if let Some(index) = self.bar_selected {
                            self.reselect_bar(index);
                        }
                    }
                } else {
                    self.end = End::Cancelled;
                }
            }
            VK_MENU | VK_F10 => self.end = End::Cancelled,
            VK_LEFT => {
                if self.depth > 1 {
                    self.close();
                } else {
                    self.move_bar(false);
                }
            }
            VK_RIGHT => {
                let opens = self.depth > 0 && {
                    let level = self.levels[self.depth - 1];
                    level
                        .selected
                        .and_then(|index| item(level.menu, index))
                        .is_some_and(|answer| answer.submenu != 0)
                };
                if opens {
                    self.open();
                } else {
                    self.move_bar(true);
                }
            }
            VK_UP | VK_DOWN => {
                if self.depth == 0 {
                    self.open();
                } else {
                    let selected = self.levels[self.depth - 1].selected;
                    if let Some(next) = self.next_item(selected, vk == VK_DOWN) {
                        self.select_item(next);
                    }
                }
            }
            VK_RETURN => self.choose(),
            _ => {}
        }
    }

    /// A character typed: the item of the current menu whose mnemonic it is selected and carried
    /// out; WM_MENUCHAR when none is.
    pub(crate) fn character(&mut self, unit: u16) {
        let menu = self.current();
        let wanted = lower(unit);
        let found = (0..count(menu)).find(|&index| {
            item(menu, index).is_some_and(|answer| mnemonic(&answer) == Some(wanted))
        });
        let found = match found {
            Some(index) => Some(index),
            None => {
                let flags = if self.depth > 0 { MF_POPUP } else { 0 };
                let answer = message::send(
                    self.owner,
                    WM_MENUCHAR,
                    u32::from(unit) | flags << 16,
                    menu as i32,
                )
                .unwrap_or(0) as u32;
                match answer >> 16 {
                    MNC_CLOSE => {
                        self.end = End::Cancelled;
                        None
                    }
                    MNC_EXECUTE | MNC_SELECT => {
                        let index = answer & 0xFFFF;
                        if answer >> 16 == MNC_SELECT {
                            self.select(index);
                            return;
                        }
                        Some(index)
                    }
                    // MNC_IGNORE: Windows beeps, and F2K has no sound to make (MessageBeep).
                    _ => None,
                }
            }
        };
        if let Some(index) = found {
            self.select(index);
            self.choose();
        }
    }
}

/// The keyboard menu loop of `owner`'s menu bar, run to its end: Alt or F10 alone (`character`
/// 0) selects the first bar item, a character the item whose mnemonic it is. Nothing for a window
/// without a menu bar, or while another loop runs in the process.
pub fn track_keyboard(owner: usize, character: u32) {
    let Some(framed) = Framed::of(owner) else {
        return;
    };
    if framed.menu == 0 || framed.style & WS_CHILD != 0 || count(framed.menu) == 0 {
        return;
    }
    if !begin_loop(owner) {
        return;
    }
    END_MENU.store(0, Ordering::Release);
    let mut tracker = Tracker {
        owner,
        bar: framed.menu,
        bar_selected: None,
        levels: [Level::default(); LEVELS],
        depth: 0,
        end: End::Running,
    };
    crate::mouse::set_capture(owner);
    let _ = message::send(owner, WM_ENTERMENULOOP, 0, 0);
    let _ = message::send(owner, WM_INITMENU, framed.menu as u32, 0);
    if character == 0 {
        tracker.select_bar(0);
    } else {
        tracker.character(character as u16);
    }

    let quit = tracker.run();
    if let End::Command(id) = tracker.end {
        let _ = imports::post_message(owner, WM_COMMAND, id & 0xFFFF, 0);
    }
    if let Some(code) = quit {
        message::post_quit_message(code as i32);
    }
}

#[cfg(test)]
mod tests {
    use rtl::user::{
        Msg,
        WM_EXITMENULOOP,
        WM_INITMENUPOPUP,
        WM_KEYDOWN,
        WM_MENUSELECT,
        WM_UNINITMENUPOPUP,
    };

    use super::*;
    use crate::menuloop::tests::*;

    /// The mnemonics, and the selection's word: a popup by its position with MF_POPUP, a command
    /// by its id.
    #[test]
    fn mnemonics_and_the_selection_word() {
        let mut answer = MenuItemAnswer::EMPTY;
        let text: std::vec::Vec<u16> = "S&cientific\tF4".encode_utf16().collect();
        answer.text[..text.len()].copy_from_slice(&text);
        answer.text_length = text.len() as u32;
        answer.id = 212;
        assert_eq!(mnemonic(&answer), Some(u16::from(b'c')));
        assert_eq!(parts(&answer).1, &text[12..]);
        assert_eq!(select_word(&answer, 1), 212 | 0x0080 << 16);
        answer.submenu = 0x1234;
        assert_eq!(select_word(&answer, 1), 1 | 0x0090 << 16);
        assert_eq!(lower(u16::from(b'V')), u16::from(b'v'));
        assert_eq!(lower(0x178), 0xFF, "Y diaeresis, beyond Latin-1");
    }

    /// Right, Down, Down and Enter after Alt: the loop's messages in order, View's popup opened
    /// and Scientific chosen, its WM_COMMAND posted after the loop's end.
    ///
    /// Pins: user32.DefWindowProcA, user32.AppendMenuW, user32.DrawMenuBar
    #[test]
    fn the_keyboard_loop_chooses_an_item() {
        let _one = LOOPS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let (window, bar, view) = window_with_menu();
        for vk in [VK_RIGHT, VK_DOWN, VK_DOWN, VK_RETURN] {
            let _ = imports::post_message(window, WM_KEYDOWN, vk, 0);
        }
        SEEN.with(|seen| seen.borrow_mut().clear());
        track_keyboard(window, 0);
        let seen = SEEN.with(|seen| seen.take());
        let (bar_menu, view_menu) = (bar as i32, view as i32);
        assert_eq!(
            seen,
            [
                (WM_ENTERMENULOOP, 0, 0),
                (WM_INITMENU, bar as u32, 0),
                (WM_MENUSELECT, 0x0090 << 16, bar_menu),
                (WM_MENUSELECT, 1 | 0x0090 << 16, bar_menu),
                (WM_INITMENUPOPUP, view as u32, 1),
                (WM_MENUSELECT, 211 | 0x0080 << 16, view_menu),
                (WM_MENUSELECT, 212 | 0x0080 << 16, view_menu),
                (WM_UNINITMENUPOPUP, view as u32, 0),
                (WM_MENUSELECT, 0xFFFF << 16, 0),
                (WM_EXITMENULOOP, 0, 0),
            ]
        );
        assert_eq!(loop_owner(), 0);
        let mut msg = Msg::default();
        assert_eq!(crate::message::next_message(&mut msg), Some(true));
        assert_eq!((msg.message, msg.wparam, msg.lparam), (WM_COMMAND, 212, 0));
        assert_eq!(draw_menu_bar(window), 1);
    }
}
