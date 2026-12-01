//! TrackMouseEvent: WM_MOUSELEAVE when the cursor leaves a window, WM_MOUSEHOVER when it rests on
//! it, as Windows 2000's win32k tracks them: one tracked window, the one under the cursor
//! (its desktop's spwndTrack), its client area or (TME_NONCLIENT) the rest of it.
//!
//! - TME_LEAVE on the window under the cursor, in the area asked for, tracks it: the move that
//!   takes the cursor out of that area (a mouse event's, SetCursorPos's) posts WM_MOUSELEAVE (or
//!   WM_NCMOUSELEAVE) to the window and ends the tracking, hover and all. On a window the cursor is
//!   not over, it posts the message at once and tracks nothing (the cursor capture's first
//!   TME_LEAVE, the cursor outside the window: WM_MOUSELEAVE within 300 ms).
//! - TME_HOVER tracks the cursor's resting: once it has stayed within the hover rectangle
//!   (SPI_GETMOUSEHOVERWIDTH by SPI_GETMOUSEHOVERHEIGHT, 4 by 4, about where it was) for the hover
//!   time (HOVER_DEFAULT: SPI_GETMOUSEHOVERTIME, 400 ms), WM_MOUSEHOVER (wParam the MK_ flags,
//!   lParam the point in client coordinates) or WM_NCMOUSEHOVER (wParam HTNOWHERE: F2K keeps no
//!   hit-test code for it, lParam the screen point) is posted, and the hover tracking ends; a move
//!   out of the rectangle starts the time again about the new place. Nothing comes due by itself:
//!   the window's thread's reads and waits look ([`hover`], [`next_due`]), as for the timers.
//! - TME_CANCEL ends the tracking of the flags given; TME_QUERY answers what is tracked for a
//!   window of the caller's (the flags, the window and the hover time while hover is tracked), all
//!   zero otherwise.
//! - A flag outside the valid ones is ERROR_INVALID_FLAGS; a handle naming no window,
//!   ERROR_INVALID_WINDOW_HANDLE (user32 checks the structure's size). Another thread's window is
//!   tracked as the caller's (the capture: TRUE).

use rtl::gdi::Rect;
use rtl::nonclient::HTNOWHERE;
use rtl::user::{
    Point,
    TrackMouseEvent,
    HOVER_DEFAULT,
    TME_CANCEL,
    TME_HOVER,
    TME_LEAVE,
    TME_NONCLIENT,
    TME_QUERY,
    TME_VALID,
    WM_MOUSEHOVER,
    WM_MOUSELEAVE,
    WM_NCMOUSEHOVER,
    WM_NCMOUSELEAVE,
};

use super::{makelong, mk_flags, position, window_at, WindowId, Windows};
use crate::sched::thread::ThreadId;
use crate::status::*;

/// SPI_GETMOUSEHOVERTIME's default, in milliseconds: HOVER_DEFAULT's time.
pub const HOVER_TIME: u32 = 400;

/// SPI_GETMOUSEHOVERWIDTH and SPI_GETMOUSEHOVERHEIGHT's default: the hover rectangle's sides.
pub const HOVER_SIZE: i32 = 4;

/// TrackMouseEvent's refusal of a flag it does not know.
pub const INVALID_FLAGS: NtStatus = NtStatus::from_win32(rtl::winerror::ERROR_INVALID_FLAGS);

/// The interrupt time's units (100 ns) in a millisecond.
const UNITS_PER_MS: u64 = 10_000;

/// What is tracked: the window, its flags (TME_HOVER, TME_LEAVE, TME_NONCLIENT), and the hover's
/// time, rectangle and due (milliseconds, MSG's clock).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Track {
    window: Option<WindowId>,
    flags: u32,
    hover_time: u32,
    hover_rect: Rect,
    hover_due: u32,
}

impl Track {
    pub const NONE: Self = Track {
        window: None,
        flags: 0,
        hover_time: 0,
        hover_rect: Rect::new(0, 0, 0, 0),
        hover_due: 0,
    };

    /// The hover rectangle about `pt`, and the hover due `time` plus the hover time.
    fn hover_from(&mut self, pt: Point, time: u32) {
        let half = HOVER_SIZE / 2;
        self.hover_rect = Rect::new(pt.x - half, pt.y - half, pt.x + half, pt.y + half);
        self.hover_due = time.wrapping_add(self.hover_time);
    }
}

/// Whether the cursor at `pt` is over `window`'s client area (or, `nonclient`, the rest of it):
/// the window is the one under the point.
fn over(windows: &Windows, window: WindowId, pt: Point, nonclient: bool) -> bool {
    let desktop = windows.thread_desktop_window(windows.window_thread(window));
    desktop.and_then(|desktop| window_at(windows, desktop, pt)) == Some(window)
        && windows.client_rect(window).contains(pt.x, pt.y) != nonclient
}

/// WM_MOUSELEAVE (or WM_NCMOUSELEAVE) posted to `window`, stamped `time`.
fn post_leave(windows: &mut Windows, window: WindowId, nonclient: bool, time: u32) {
    let message = if nonclient {
        WM_NCMOUSELEAVE
    } else {
        WM_MOUSELEAVE
    };
    post(windows, window, message, 0, 0, time);
}

/// `message` posted to `window`'s thread, stamped `time`; lost when the queue cannot take it, as a
/// post of the system's is.
fn post(
    windows: &mut Windows,
    window: WindowId,
    message: u32,
    wparam: u32,
    lparam: u32,
    time: u32,
) {
    let thread = windows.window_thread(window);
    let hwnd = windows.handle_of(window);
    let lparam = lparam as i32;
    let _lost = super::super::queue::post(windows, thread, hwnd, message, wparam, lparam, time);
}

/// TrackMouseEvent of `caller` with `tme` (its size checked), the cursor on `screen`, at `time`
/// (milliseconds): see the module's description; TME_QUERY's answer written into `tme`.
pub fn track_mouse_event(
    windows: &mut Windows,
    caller: ThreadId,
    tme: &mut TrackMouseEvent,
    screen: Rect,
    time: u32,
) -> Result<(), NtStatus> {
    if tme.flags & !TME_VALID != 0 {
        return Err(INVALID_FLAGS);
    }
    let stale = windows.input.cursor.track.window;
    if stale.is_some_and(|w| !windows.is_live(w)) {
        windows.input.cursor.track = Track::NONE;
    }
    if tme.flags & TME_QUERY != 0 {
        let track = windows.input.cursor.track;
        let mine = track
            .window
            .filter(|&w| windows.window_thread(w) == caller && track.flags != 0);
        *tme = TrackMouseEvent {
            cb_size: tme.cb_size,
            flags: if mine.is_some() { track.flags } else { 0 },
            hwnd: mine.map_or(0, |w| windows.handle_of(w)),
            hover_time: match mine {
                Some(_) if track.flags & TME_HOVER != 0 => track.hover_time,
                _ => 0,
            },
        };
        return Ok(());
    }
    let window = windows
        .window_from_handle(tme.hwnd)
        .ok_or(STATUS_INVALID_HANDLE)?;
    let wanted = tme.flags & (TME_HOVER | TME_LEAVE);
    let nonclient = tme.flags & TME_NONCLIENT;
    let track = &mut windows.input.cursor.track;
    let same = track.window == Some(window) && track.flags & TME_NONCLIENT == nonclient;
    if tme.flags & TME_CANCEL != 0 {
        if same {
            track.flags &= !wanted;
            if track.flags & (TME_HOVER | TME_LEAVE) == 0 {
                *track = Track::NONE;
            }
        }
        return Ok(());
    }
    let at = position(windows, screen);
    if !over(windows, window, at, nonclient != 0) {
        if wanted & TME_LEAVE != 0 {
            post_leave(windows, window, nonclient != 0, time);
        }
        return Ok(());
    }
    let track = &mut windows.input.cursor.track;
    if !same {
        *track = Track {
            window: Some(window),
            flags: nonclient,
            ..Track::NONE
        };
    }
    track.flags |= wanted;
    if wanted & TME_HOVER != 0 {
        track.hover_time = match tme.hover_time {
            HOVER_DEFAULT => HOVER_TIME,
            ms => ms,
        };
        track.hover_from(at, time);
    }
    Ok(())
}

/// The cursor moved to `pt` at `time` (milliseconds): a tracked window it left posted
/// WM_MOUSELEAVE (when its leaving is tracked) and its tracking ended; a move out of the hover
/// rectangle starts the hover time again.
pub fn moved(windows: &mut Windows, pt: Point, time: u32) {
    let track = windows.input.cursor.track;
    let Some(window) = track.window else {
        return;
    };
    if !windows.is_live(window) {
        windows.input.cursor.track = Track::NONE;
        return;
    }
    let nonclient = track.flags & TME_NONCLIENT != 0;
    if !over(windows, window, pt, nonclient) {
        windows.input.cursor.track = Track::NONE;
        if track.flags & TME_LEAVE != 0 {
            post_leave(windows, window, nonclient, time);
        }
        return;
    }
    let track = &mut windows.input.cursor.track;
    if track.flags & TME_HOVER != 0 && !track.hover_rect.contains(pt.x, pt.y) {
        track.hover_from(pt, time);
    }
}

/// `thread`'s hover, when its due came by `now` (interrupt time): WM_MOUSEHOVER (or
/// WM_NCMOUSEHOVER) posted to the tracked window, and the hover's tracking ended.
pub fn hover(windows: &mut Windows, thread: ThreadId, now: u64) {
    let track = windows.input.cursor.track;
    let Some(window) = track.window else {
        return;
    };
    let time = super::super::queue::millis(now);
    if track.flags & TME_HOVER == 0
        || windows.window_thread(window) != thread
        || (time.wrapping_sub(track.hover_due) as i32) < 0
    {
        return;
    }
    let flags = track.flags & !TME_HOVER;
    windows.input.cursor.track = if flags & TME_LEAVE != 0 {
        Track { flags, ..track }
    } else {
        Track::NONE
    };
    if !windows.is_live(window) {
        return;
    }
    let at = windows.input.cursor.at.unwrap_or_default();
    if track.flags & TME_NONCLIENT != 0 {
        post(
            windows,
            window,
            WM_NCMOUSEHOVER,
            HTNOWHERE,
            makelong(at.x, at.y),
            time,
        );
    } else {
        let client = windows.client_rect(window);
        let wparam = mk_flags(&windows.input.keys);
        let lparam = makelong(at.x - client.left, at.y - client.top);
        post(windows, window, WM_MOUSEHOVER, wparam, lparam, time);
    }
}

/// When `thread`'s hover next comes due (interrupt time, `now` the time now); none while no hover
/// of its window's is tracked.
pub fn next_due(windows: &Windows, thread: ThreadId, now: u64) -> Option<u64> {
    let track = windows.input.cursor.track;
    let window = track.window.filter(|_| track.flags & TME_HOVER != 0)?;
    if windows.window_thread(window) != thread {
        return None;
    }
    let left = track
        .hover_due
        .wrapping_sub(super::super::queue::millis(now)) as i32;
    Some(now + u64::from(left.max(0) as u32) * UNITS_PER_MS)
}
