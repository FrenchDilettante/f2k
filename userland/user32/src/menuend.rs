//! The menu loop's end ([`crate::menuloop`]): the popups closed (innermost first), the mouse
//! capture released (the owner's WM_CAPTURECHANGED, lParam NULL), the menu-closed WM_MENUSELECT
//! (0xFFFF, no menu) and WM_EXITMENULOOP. Windows 2000 releases the capture *before* the popups
//! close when the loop was ended from outside (EndMenu, WM_CANCELMODE) or is TrackPopupMenu's
//! over a popup of its own, and *after* them when the loop ended on its own — a command chosen,
//! a press outside the menus, a key.

use core::sync::atomic::Ordering;

use rtl::user::{WM_EXITMENULOOP, WM_MENUSELECT};

use crate::menubar::*;
use crate::menuloop::Tracker;
use crate::message;

impl Tracker {
    /// The end: the capture released and the popups closed, in the order the loop's end calls
    /// for (before the popups when [`Tracker::ended_externally`] or [`Tracker::capture_first`]),
    /// the menu-closed WM_MENUSELECT, the bar redrawn as it rests, WM_EXITMENULOOP.
    pub(crate) fn finish(&mut self) {
        let capture_first = self.capture_first || self.ended_externally;
        if capture_first {
            crate::mouse::cancel_capture(self.owner);
        }
        while self.depth > 0 {
            self.close();
        }
        if !capture_first {
            crate::mouse::cancel_capture(self.owner);
        }
        let _ = message::send(self.owner, WM_MENUSELECT, 0xFFFF << 16, 0);
        OWNER.store(0, Ordering::Release);
        BAR_SELECTED.store(u32::MAX, Ordering::Release);
        BAR_OPEN.store(0, Ordering::Release);
        redraw_bar(self.owner);
        let popup = match self.system {
            Some(system) => system.tracked,
            None => self.tracks_popup(),
        } as u32;
        let _ = message::send(self.owner, WM_EXITMENULOOP, popup, 0);
    }
}
