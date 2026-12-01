//! The mouse's settings and the cursor's clip: the double-click time (GetDoubleClickTime,
//! SetDoubleClickTime), the buttons' swap (SwapMouseButton, SM_SWAPBUTTON) and the rectangle the
//! cursor is kept in (ClipCursor, GetClipCursor), each the system's, as Windows 2000's win32k
//! keeps them (gdtDblClk, the swap flag and grcCursorClip).
//!
//! - **The double-click time** is 500 ms at the boot. SetDoubleClickTime(0) puts that default back,
//!   and a time past 5,000 ms is 5,000 (the cursor capture: 0 gives 500, 6,000 gives 5,000, 10
//!   stays 10). It is the one time win32k's double-click synthesis ([`super::convert`]), user32's
//!   menu loop and the system menu's double-click read.
//! - **The swap** exchanges the left and right buttons of every mouse event, SendInput's and the
//!   mouse's alike, before the input path sees it: MOUSEEVENTF_LEFTDOWN presses the right button
//!   (WM_RBUTTONDOWN, VK_RBUTTON). SwapMouseButton answers whether they were swapped before.
//! - **The clip** keeps the cursor in a rectangle of the screen: a mouse event's move, SetCursorPos
//!   and so the move and size loop's moves stop at its edges, its right and bottom edges outside it
//!   (the capture's SetCursorPos to the screen's last pixel lands one pixel in from them).
//!   ClipCursor cuts its rectangle to the screen side by side, keeping an empty one as it is (the
//!   capture: an empty rectangle reads back unchanged, and SetCursorPos(0, 0) lands at its corner);
//!   an inverted rectangle fails with ERROR_ACCESS_DENIED and leaves the clip as it was; NULL frees
//!   the cursor. The cursor moves into a new clip at once. GetClipCursor answers the screen when
//!   nothing clips it.

use rtl::gdi::Rect;
use rtl::user::{
    MouseInput,
    Point,
    MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP,
};

use super::Windows;
use crate::status::NtStatus;

/// GetDoubleClickTime's default, in milliseconds: how soon a second press must follow the first.
pub const DOUBLE_CLICK_TIME: u32 = 500;

/// The longest double-click time SetDoubleClickTime takes, in milliseconds.
pub const LONGEST_DOUBLE_CLICK_TIME: u32 = 5000;

/// ClipCursor's refusal of an inverted rectangle: ERROR_ACCESS_DENIED, as the capture shows.
pub const INVERTED_CLIP: NtStatus = NtStatus::from_win32(rtl::winerror::ERROR_ACCESS_DENIED);

/// The mouse's settings and the cursor's clip, the system's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The double-click time, in milliseconds.
    pub double_click_time: u32,
    /// The left and right buttons are swapped.
    pub swapped: bool,
    /// The rectangle the cursor is kept in; none: the screen.
    clip: Option<Rect>,
}

impl Settings {
    pub const DEFAULT: Self = Settings {
        double_click_time: DOUBLE_CLICK_TIME,
        swapped: false,
        clip: None,
    };

    /// SetDoubleClickTime: the time `ms`, 0 for the default, at most the longest.
    pub fn set_double_click_time(&mut self, ms: u32) {
        self.double_click_time = match ms {
            0 => DOUBLE_CLICK_TIME,
            ms => ms.min(LONGEST_DOUBLE_CLICK_TIME),
        };
    }

    /// SwapMouseButton: the buttons swapped (`swap`) or not; whether they were before.
    pub fn swap(&mut self, swap: bool) -> bool {
        core::mem::replace(&mut self.swapped, swap)
    }

    /// The mouse event `event` as the input path takes it: its left and right buttons' flags
    /// exchanged while the buttons are swapped.
    pub fn swapped_event(&self, event: &MouseInput) -> MouseInput {
        if !self.swapped {
            return *event;
        }
        let pairs = [
            (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_RIGHTDOWN),
            (MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTUP),
        ];
        let mut flags = event.flags;
        for (left, right) in pairs {
            let (l, r) = (event.flags & left != 0, event.flags & right != 0);
            flags &= !(left | right);
            flags |= if l { right } else { 0 } | if r { left } else { 0 };
        }
        MouseInput { flags, ..*event }
    }

    /// The rectangle the cursor is kept in on `screen`: the clip, else the screen.
    pub fn clip_rect(&self, screen: Rect) -> Rect {
        self.clip.unwrap_or(screen)
    }

    /// `pt` kept in the clip on `screen`: on the screen, then in the clip, its right and bottom
    /// edges outside it (an empty clip holds the point at its top-left corner).
    pub fn confine(&self, pt: Point, screen: Rect) -> Point {
        let pt = super::clamp(pt, screen);
        let Some(clip) = self.clip else {
            return pt;
        };
        Point {
            x: pt.x.min(clip.right - 1).max(clip.left),
            y: pt.y.min(clip.bottom - 1).max(clip.top),
        }
    }
}

/// ClipCursor: the cursor kept in `rect` cut to `screen` (none frees it), and moved into it at
/// once; [`INVERTED_CLIP`] for an inverted rectangle, the clip left as it was.
pub fn clip_cursor(
    windows: &mut Windows,
    rect: Option<Rect>,
    screen: Rect,
) -> Result<(), NtStatus> {
    let settings = &mut windows.input.cursor.settings;
    match rect {
        None => settings.clip = None,
        Some(rect) if rect.left > rect.right || rect.top > rect.bottom => {
            return Err(INVERTED_CLIP);
        }
        Some(rect) => {
            settings.clip = Some(Rect {
                left: rect.left.max(screen.left),
                top: rect.top.max(screen.top),
                right: rect.right.min(screen.right),
                bottom: rect.bottom.min(screen.bottom),
            });
        }
    }
    let at = super::position(windows, screen);
    let confined = windows.input.cursor.settings.confine(at, screen);
    windows.input.cursor.at = Some(confined);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 640, 480);

    /// The cursor capture's dblclk section: 0 is the default, 6,000 is 5,000.
    #[test]
    fn the_double_click_time_has_a_default_and_a_ceiling() {
        let mut s = Settings::DEFAULT;
        assert_eq!(s.double_click_time, 500);
        for (set, read) in [(700, 700), (0, 500), (10, 10), (6000, 5000)] {
            s.set_double_click_time(set);
            assert_eq!(s.double_click_time, read);
        }
    }

    /// The cursor capture's swap section: each answer the state before.
    #[test]
    fn swapping_answers_the_state_before_and_exchanges_the_buttons() {
        let mut s = Settings::DEFAULT;
        assert!(!s.swap(true));
        assert!(s.swap(true));
        let press = MouseInput {
            flags: MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_RIGHTUP | 1,
            ..MouseInput::default()
        };
        assert_eq!(
            s.swapped_event(&press).flags,
            MOUSEEVENTF_RIGHTDOWN | MOUSEEVENTF_LEFTUP | 1
        );
        assert!(s.swap(false));
        assert!(!s.swap(false));
        assert_eq!(s.swapped_event(&press), press);
    }

    /// The cursor capture's clip section, on 640x480: (160, 120, 320, 240) holds the cursor one
    /// pixel in from its right and bottom; a rectangle partly off the screen is cut to it; an
    /// empty one holds the cursor at its corner.
    #[test]
    fn the_clip_keeps_the_cursor_in() {
        let mut s = Settings::DEFAULT;
        assert_eq!(s.clip_rect(SCREEN), SCREEN);
        s.clip = Some(Rect::new(160, 120, 320, 240));
        let at = |x, y| Point { x, y };
        assert_eq!(s.confine(at(0, 0), SCREEN), at(160, 120));
        assert_eq!(s.confine(at(639, 479), SCREEN), at(319, 239));
        assert_eq!(s.confine(at(213, 0), SCREEN), at(213, 120));
        assert_eq!(s.confine(at(213, 160), SCREEN), at(213, 160));
        s.clip = Some(Rect::new(160, 120, 160, 120));
        assert_eq!(s.confine(at(0, 0), SCREEN), at(160, 120));
    }
}
