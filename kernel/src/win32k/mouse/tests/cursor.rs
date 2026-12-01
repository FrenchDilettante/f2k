//! The cursor APIs' host tests, on the mousein rig: each queue's cursor (SetCursor, GetCursor,
//! GetCursorInfo), the clip, the buttons' swap, the double-click time, TrackMouseEvent's leave and
//! hover, and the moves GetMouseMovePointsEx answers; each case's expectations the cursor
//! capture's.

use rtl::icon::RT_CURSOR;
use rtl::user::{
    TrackMouseEvent,
    CURSOR_SHOWING,
    HOVER_DEFAULT,
    MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP,
    TME_CANCEL,
    TME_HOVER,
    TME_LEAVE,
    TME_QUERY,
    WM_MOUSEHOVER,
    WM_MOUSELEAVE,
    WM_RBUTTONDOWN,
    WM_RBUTTONUP,
};

use super::*;
use crate::win32k::mouse::settings::{clip_cursor, INVERTED_CLIP};
use crate::win32k::mouse::track::{next_due, track_mouse_event, HOVER_TIME};

/// The interrupt time of `ms` milliseconds.
fn at_ms(ms: u64) -> u64 {
    ms * 10_000
}

impl Rig {
    /// The stock cursor of `id`'s handle.
    fn stock(&self, id: u16) -> u32 {
        let cursors = &self.m.classes.cursors;
        cursors
            .find_existing(0, 0, u32::from(id), 32, 32, u32::from(RT_CURSOR))
            .unwrap()
    }

    /// The messages posted to the thread read out at `now`, the input read too (its mouse
    /// messages' windows asked as [`Rig::pump`] asks them): their numbers.
    fn posted(&mut self, now: u64) -> Vec<u32> {
        let all = crate::win32k::queue::Filter::new(
            0,
            0,
            0,
            rtl::user::PM_QS_INPUT | rtl::user::PM_QS_SENDMESSAGE | rtl::user::PM_QS_POSTMESSAGE,
        );
        let mut got = Vec::new();
        loop {
            match read(self.m, self.t, &all, now) {
                Taken::Sent(_) => assert!(end_sent(&mut self.m.windows, self.t, 0)),
                Taken::Prepare {
                    entry, window, pt, ..
                } => {
                    let p = prepared(&self.m.windows, &self.m.classes, window, pt, HTCLIENT);
                    keep_prepared(&mut self.m.windows, self.t, entry, p);
                }
                Taken::Message(msg) => got.push(msg.message),
                Taken::Mouse(_) => {}
                Taken::Nothing { .. } => return got,
            }
        }
    }

    /// SetCursorPos out of the window, nothing read.
    fn move_out(&mut self) {
        let pt = self.screen(self.window, -20, -20);
        set_cursor_pos(&mut self.m.windows, pt.x, pt.y, SCREEN, 0);
    }

    /// TrackMouseEvent of the rig's thread at `time` with `flags` on `hwnd`: its answer and the
    /// structure after.
    fn track(&mut self, flags: u32, hwnd: Hwnd, hover: u32, time: u32) -> TrackMouseEvent {
        let mut tme = TrackMouseEvent {
            cb_size: 16,
            flags,
            hwnd,
            hover_time: hover,
        };
        track_mouse_event(&mut self.m.windows, self.t, &mut tme, SCREEN, time).unwrap();
        tme
    }
}

/// The setget section: each queue's cursor starts as the hourglass; SetCursor answers the one it
/// replaces; another thread's SetCursor leaves this one's; a handle naming no cursor fails and
/// leaves it.
#[test]
fn each_queue_has_its_cursor() {
    let rig = Rig::new();
    let (arrow, wait, cross) = (rig.stock(32512), rig.stock(32514), rig.stock(32515));
    let other = thread(rig.m, 2, 0x44);
    let windows = &mut rig.m.windows;
    let classes = &rig.m.classes;
    assert_eq!(set_cursor(windows, classes, rig.t, arrow), Ok(wait));
    assert_eq!(get_cursor(windows, rig.t), arrow);
    assert_eq!(get_cursor(windows, other), wait);
    assert_eq!(set_cursor(windows, classes, other, cross), Ok(wait));
    assert_eq!(
        get_cursor(windows, rig.t),
        arrow,
        "the other thread's is its own"
    );
    assert_eq!(set_cursor(windows, classes, rig.t, 0), Ok(arrow));
    assert_eq!(set_cursor(windows, classes, rig.t, arrow), Ok(0));
    assert_eq!(
        set_cursor(windows, classes, rig.t, 0x1234_5678),
        Err(crate::win32k::icon::INVALID_CURSOR_HANDLE)
    );
    assert_eq!(get_cursor(windows, rig.t), arrow);
}

/// The info section: over the thread's window, CURSOR_SHOWING with its count at 0, the thread's
/// cursor and the cursor's place; hidden with its count below 0.
#[test]
fn the_cursor_info_is_the_queues_under_it() {
    let mut rig = Rig::new();
    let cross = rig.stock(32515);
    let (w, h) = rig.client_size();
    rig.place(w / 2, h / 2);
    crate::win32k::queue::show_cursor(&mut rig.m.windows, rig.t, true);
    crate::win32k::queue::set_queue_cursor(&mut rig.m.windows, rig.t, cross);
    let info = cursor_info(&rig.m.windows, SCREEN, 0);
    assert_eq!(info.flags, CURSOR_SHOWING);
    assert_eq!(info.cursor, cross);
    assert_eq!(info.pt, rig.screen(rig.window, w / 2, h / 2));
    crate::win32k::queue::show_cursor(&mut rig.m.windows, rig.t, false);
    crate::win32k::queue::show_cursor(&mut rig.m.windows, rig.t, false);
    assert_eq!(cursor_info(&rig.m.windows, SCREEN, 0).flags, 0);
    rig.place(-200, -200);
    assert_eq!(
        cursor_info(&rig.m.windows, SCREEN, 0).flags,
        CURSOR_SHOWING,
        "over the desktop, the desktop thread's count"
    );
}

/// The clip section: a rectangle partly off the screen is cut to it and the cursor moved into it;
/// an inverted one is refused and leaves the clip; moves of every kind stay in; NULL frees it.
#[test]
fn the_clip_holds_every_move() {
    let mut rig = Rig::new();
    let windows = &mut rig.m.windows;
    assert_eq!(
        clip_cursor(windows, Some(Rect::new(590, 440, 740, 580)), SCREEN),
        Ok(())
    );
    let settings = windows.input.cursor.settings;
    assert_eq!(settings.clip_rect(SCREEN), Rect::new(590, 440, 640, 480));
    assert_eq!(position(windows, SCREEN), Point { x: 590, y: 440 });
    assert_eq!(
        clip_cursor(windows, Some(Rect::new(320, 240, 160, 120)), SCREEN),
        Err(INVERTED_CLIP)
    );
    assert_eq!(
        windows.input.cursor.settings.clip_rect(SCREEN),
        Rect::new(590, 440, 640, 480)
    );
    clip_cursor(windows, Some(Rect::new(160, 120, 320, 240)), SCREEN).unwrap();
    set_cursor_pos(windows, 0, 0, SCREEN, 0);
    assert_eq!(position(windows, SCREEN), Point { x: 160, y: 120 });
    let far = MouseInput {
        dx: 500,
        dy: 500,
        flags: MOUSEEVENTF_MOVE,
        ..MouseInput::default()
    };
    mouse_event(windows, &far, SCREEN, 0);
    assert_eq!(position(windows, SCREEN), Point { x: 319, y: 239 });
    let corner = MouseInput {
        flags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
        ..MouseInput::default()
    };
    mouse_event(windows, &corner, SCREEN, 0);
    assert_eq!(position(windows, SCREEN), Point { x: 160, y: 120 });
    clip_cursor(windows, None, SCREEN).unwrap();
    assert_eq!(windows.input.cursor.settings.clip_rect(SCREEN), SCREEN);
    set_cursor_pos(windows, 0, 0, SCREEN, 0);
    assert_eq!(position(windows, SCREEN), Point { x: 0, y: 0 });
}

/// Swapped buttons: SendInput's left press is the right button's.
#[test]
fn swapped_buttons_press_the_other() {
    let mut rig = Rig::new();
    let (w, h) = rig.client_size();
    rig.place(w / 2, h / 2);
    assert!(!rig.m.windows.input.cursor.settings.swap(true));
    let buttons = |rig: &mut Rig, down, up| {
        rig.inject(&[button(down), button(up)]);
        let got = rig.pump().into_iter().map(|msg| msg.message);
        got.filter(|&message| message != WM_MOUSEMOVE)
            .collect::<Vec<_>>()
    };
    let got = buttons(&mut rig, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP);
    assert_eq!(got, [WM_RBUTTONDOWN, WM_RBUTTONUP]);
    rig.m.windows.input.cursor.settings.swap(false);
    let got = buttons(&mut rig, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP);
    assert_eq!(got, [WM_RBUTTONDOWN, WM_RBUTTONUP]);
}

/// The double-click time is the setting's: 200 ms apart doubles at 500, not at 10.
#[test]
fn the_double_click_time_is_the_settings() {
    let mut rig = Rig::new();
    let window = rig.id(rig.window);
    let pt = rig.screen(rig.window, 50, 50);
    let msg = Msg {
        hwnd: rig.window,
        message: WM_LBUTTONDOWN,
        wparam: MK_LBUTTON,
        lparam: 0,
        time: 1000,
        pt,
    };
    let first = Click {
        message: WM_LBUTTONDOWN,
        hwnd: rig.window,
        time: 800,
        pt,
    };
    let prepared = Prepared {
        hwnd: rig.window,
        pt,
        hit: HTCLIENT,
        dblclks: true,
    };
    let message = |rig: &Rig| convert(&rig.m.windows, window, &msg, &prepared, Some(first)).1;
    assert_eq!(message(&rig), WM_LBUTTONDBLCLK);
    rig.m
        .windows
        .input
        .cursor
        .settings
        .set_double_click_time(10);
    assert_eq!(message(&rig), WM_LBUTTONDOWN);
}

/// The track section's leave: outside the window, WM_MOUSELEAVE at once and nothing tracked;
/// inside, tracked (TME_QUERY's flags 2, the window, hover time 0), WM_MOUSELEAVE on the move out
/// and the tracking ended; cancelled, nothing on the move out.
#[test]
fn leaving_is_tracked() {
    let mut rig = Rig::new();
    let (w, h) = rig.client_size();
    let window = rig.window;
    rig.place(-20, -20);
    rig.track(TME_LEAVE, window, 0, 0);
    assert_eq!(rig.posted(0), [WM_MOUSELEAVE]);
    assert_eq!(rig.track(TME_QUERY, 0, 0, 0).flags, 0);

    rig.place(w / 2, h / 2);
    rig.track(TME_LEAVE, window, 0, 0);
    let query = rig.track(TME_QUERY, 0, 0, 0);
    assert_eq!(
        (query.flags, query.hwnd, query.hover_time),
        (TME_LEAVE, window, 0)
    );
    assert_eq!(rig.posted(0), []);
    rig.move_out();
    assert_eq!(rig.posted(0), [WM_MOUSELEAVE]);
    assert_eq!(rig.track(TME_QUERY, 0, 0, 0).hwnd, 0);

    rig.place(w / 2, h / 2);
    rig.track(TME_LEAVE, window, 0, 0);
    rig.track(TME_LEAVE | TME_CANCEL, window, 0, 0);
    assert_eq!(rig.track(TME_QUERY, 0, 0, 0).flags, 0);
    rig.move_out();
    assert_eq!(rig.posted(0), []);

    let mut bad = TrackMouseEvent {
        cb_size: 16,
        flags: TME_LEAVE,
        ..TrackMouseEvent::default()
    };
    let windows = &mut rig.m.windows;
    assert_eq!(
        track_mouse_event(windows, rig.t, &mut bad, SCREEN, 0),
        Err(crate::status::STATUS_INVALID_HANDLE)
    );
    bad.flags = 0x100;
    assert_eq!(
        track_mouse_event(windows, rig.t, &mut bad, SCREEN, 0),
        Err(crate::win32k::mouse::track::INVALID_FLAGS)
    );
}

/// The track section's hover: HOVER_DEFAULT is 400 ms, the due the thread waits for; nothing
/// before it, WM_MOUSEHOVER at it and the hover's tracking ended; a move out of the hover
/// rectangle starts the time again.
#[test]
fn hovering_is_tracked() {
    let mut rig = Rig::new();
    let (w, h) = rig.client_size();
    let window = rig.window;
    rig.place(w / 2, h / 2);
    rig.track(TME_HOVER, window, HOVER_DEFAULT, 1000);
    let query = rig.track(TME_QUERY, 0, 0, 1000);
    assert_eq!((query.flags, query.hover_time), (TME_HOVER, HOVER_TIME));
    assert_eq!(
        next_due(&rig.m.windows, rig.t, at_ms(1000)),
        Some(at_ms(1400))
    );
    assert_eq!(rig.posted(at_ms(1399)), []);
    assert_eq!(rig.posted(at_ms(1400)), [WM_MOUSEHOVER]);
    assert_eq!(rig.track(TME_QUERY, 0, 0, 1400).flags, 0);
    assert_eq!(next_due(&rig.m.windows, rig.t, at_ms(1400)), None);

    rig.track(TME_HOVER, window, 100, 2000);
    let pt = rig.screen(window, w / 2 + 10, h / 2);
    set_cursor_pos(&mut rig.m.windows, pt.x, pt.y, SCREEN, 2050);
    assert_eq!(
        next_due(&rig.m.windows, rig.t, at_ms(2050)),
        Some(at_ms(2150)),
        "the move out of the hover rectangle starts it again"
    );
    assert_eq!(rig.posted(at_ms(2149)), []);
    assert_eq!(rig.posted(at_ms(2150)), [WM_MOUSEHOVER]);
}

/// The points section: each move event kept, SetCursorPos's not, newest first.
#[test]
fn the_moves_are_kept() {
    let mut rig = Rig::new();
    let (w, h) = rig.client_size();
    for (x, time) in [(w / 2 - 40, 10), (w / 2 - 20, 20), (w / 2, 30)] {
        let event = rig.move_to(x, h / 2);
        mouse_event(&mut rig.m.windows, &event, SCREEN, time);
    }
    rig.place(10, 10);
    let at = rig.screen(rig.window, w / 2, h / 2);
    let from = rtl::user::MouseMovePoint {
        x: at.x,
        y: at.y,
        ..rtl::user::MouseMovePoint::default()
    };
    let mut out = [rtl::user::MouseMovePoint::default(); 64];
    let history = &rig.m.windows.input.cursor.history;
    assert_eq!(history.points(16, &from, &mut out, 1, SCREEN), Ok(3));
    assert_eq!((out[0].x, out[0].time), (at.x, 30));
    assert_eq!(out[1].x, at.x - 20);
    let placed = rig.screen(rig.window, 10, 10);
    let from = rtl::user::MouseMovePoint {
        x: placed.x,
        y: placed.y,
        ..from
    };
    assert_eq!(
        history.points(16, &from, &mut out, 1, SCREEN),
        Err(crate::win32k::mouse::history::POINT_NOT_FOUND)
    );
}
