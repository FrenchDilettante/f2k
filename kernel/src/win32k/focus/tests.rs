//! The focus, activation, enabling and capture host tests.

use rtl::user::{PM_QS_SENDMESSAGE, WS_CAPTION, WS_POPUP};
use rtl::window::{SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE};

use super::*;
use crate::sync::ShortLock;
use crate::win32k::queue::rig::*;
use crate::win32k::queue::{end_sent, head_of, Filter, QueueSession, Taken};
use crate::win32k::window::{Hold, Hwnd, Locked, WindowManager};

/// The messages the focus fixture's procedure records.
const RECORDED: [u32; 7] = [
    WM_SETFOCUS,
    WM_KILLFOCUS,
    WM_ENABLE,
    WM_ACTIVATE,
    WM_NCACTIVATE,
    WM_ACTIVATEAPP,
    WM_CANCELMODE,
];

/// A record: the window, the message, its wParam and lParam.
type Record = (Hwnd, u32, u32, i32);

/// The focus fixture's windows, made and shown as its setup makes them.
struct Rig {
    m: &'static mut WindowManager,
    t: ThreadId,
    top1: Hwnd,
    top2: Hwnd,
    child1: Hwnd,
    child2: Hwnd,
    hidden: Hwnd,
}

impl Rig {
    fn id(&self, handle: Hwnd) -> WindowId {
        self.m.windows.window_from_handle(handle).unwrap()
    }

    /// Deliver the sent messages as user32 does for the fixture's procedure, which hands each
    /// to DefWindowProc: WM_NCACTIVATE answered TRUE, a WM_ACTIVATE activating a window gives
    /// it the focus. The recorded
    /// ones, in order.
    fn settle(&mut self) -> Vec<Record> {
        let only_sent = Filter::new(0, 0, 0, PM_QS_SENDMESSAGE);
        let mut got = Vec::new();
        while let Taken::Sent(id) = read(self.m, self.t, &only_sent, 0) {
            let msg = head_of(&self.m.windows, id).unwrap().msg;
            if RECORDED.contains(&msg.message) {
                got.push((msg.hwnd, msg.message, msg.wparam, msg.lparam));
            }
            // DefWindowProc's answers: WM_NCACTIVATE's TRUE lets the activation go on.
            let answer = (msg.message == WM_NCACTIVATE) as i32;
            assert!(end_sent(&mut self.m.windows, self.t, answer));
            if msg.message == WM_ACTIVATE && msg.wparam == WA_ACTIVE {
                let window = self.m.windows.window_from_handle(msg.hwnd).unwrap();
                let WindowManager {
                    windows, classes, ..
                } = &mut *self.m;
                activate_focus(&mut QueueSession::new(windows, classes), window);
            }
        }
        got
    }

    fn set_focus(&mut self, target: Option<Hwnd>) -> (Hwnd, Vec<Record>) {
        let target = target.map(|h| self.id(h));
        let WindowManager {
            windows, classes, ..
        } = &mut *self.m;
        let had = set_focus(&mut QueueSession::new(windows, classes), self.t, target);
        let had = handle(windows, had);
        (had, self.settle())
    }

    fn set_active(&mut self, target: Hwnd) -> (Hwnd, Vec<Record>) {
        let target = self.id(target);
        let WindowManager {
            windows, classes, ..
        } = &mut *self.m;
        let had = set_active_window(
            &mut QueueSession::new(windows, classes),
            self.t,
            Some(target),
        );
        let had = handle(windows, had);
        (had, self.settle())
    }

    fn enable(&mut self, target: Hwnd, enable: bool) -> (bool, Vec<Record>) {
        let target = self.id(target);
        let WindowManager {
            windows, classes, ..
        } = &mut *self.m;
        let was = enable_window(&mut QueueSession::new(windows, classes), target, enable);
        (was, self.settle())
    }

    fn destroy(&mut self, target: Hwnd) -> Vec<Record> {
        let WindowManager {
            windows, classes, ..
        } = &mut *self.m;
        assert_eq!(
            Windows::destroy_window_handle(
                &mut QueueSession::new(windows, classes),
                self.t,
                target
            ),
            Ok(true)
        );
        self.settle()
    }

    /// GetFocus, GetActiveWindow and GetForegroundWindow.
    fn state(&self) -> (Hwnd, Hwnd, Hwnd) {
        let w = &self.m.windows;
        (
            handle(w, focus_window(w, self.t)),
            handle(w, active_window(w, self.t)),
            handle(w, foreground_window(w)),
        )
    }
}

/// The focus fixture's setup: top1 with its children (child1 and child2 visible, hidden not),
/// a window made and destroyed, top2 when asked for; top1 shown, top2 shown without
/// activation, top1 made the foreground window; the messages delivered.
fn setup(with_top2: bool) -> Rig {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let top1 = window_at(m, atom, t, WS_POPUP | WS_CAPTION, 0, 40, 40, 200, 120);
    let child = WS_CHILD | WS_VISIBLE;
    let child1 = window_at(m, atom, t, child, top1, 10, 10, 60, 30);
    let child2 = window_at(m, atom, t, child, top1, 80, 10, 60, 30);
    let hidden = window_at(m, atom, t, WS_CHILD, top1, 10, 60, 60, 30);
    let dead = popup(m, atom, t);
    let mut rig = Rig {
        m,
        t,
        top1,
        top2: 0,
        child1,
        child2,
        hidden,
    };
    rig.destroy(dead);
    if with_top2 {
        rig.top2 = window_at(rig.m, atom, t, WS_POPUP | WS_CAPTION, 0, 260, 40, 200, 120);
    }
    WindowManager::show_window(
        &mut QueueSession::new(&mut rig.m.windows, &mut rig.m.classes),
        top1,
        SW_SHOW,
    )
    .unwrap();
    if with_top2 {
        WindowManager::show_window(
            &mut QueueSession::new(&mut rig.m.windows, &mut rig.m.classes),
            rig.top2,
            SW_SHOWNOACTIVATE,
        )
        .unwrap();
    }
    let id = rig.id(top1);
    let WindowManager {
        windows, classes, ..
    } = &mut *rig.m;
    assert!(set_foreground_window(
        &mut QueueSession::new(windows, classes),
        t,
        id
    ));
    rig.settle();
    assert_eq!(rig.state(), (top1, top1, top1));
    rig
}

/// The focus capture's focus block: each SetFocus answers the window that had the focus and
/// sends WM_KILLFOCUS and WM_SETFOCUS, nothing for the focus window itself; NULL takes the
/// focus from every window; a hidden child takes it; the active window stays top1.
#[test]
fn the_focus_block() {
    let mut r = setup(false);
    let (top1, child1, child2, hidden) = (r.top1, r.child1, r.child2, r.hidden);
    let moved =
        |from: Hwnd, to: Hwnd| vec![(from, WM_KILLFOCUS, to, 0), (to, WM_SETFOCUS, from, 0)];
    assert_eq!(r.set_focus(Some(child1)), (top1, moved(top1, child1)));
    assert_eq!(r.set_focus(Some(child2)), (child1, moved(child1, child2)));
    assert_eq!(r.set_focus(Some(child2)), (child2, vec![]));
    assert_eq!(r.set_focus(Some(top1)), (child2, moved(child2, top1)));
    assert_eq!(r.set_focus(Some(child1)), (top1, moved(top1, child1)));
    assert_eq!(
        r.set_focus(None),
        (child1, vec![(child1, WM_KILLFOCUS, 0, 0)])
    );
    assert_eq!(
        r.set_focus(Some(child2)),
        (0, vec![(child2, WM_SETFOCUS, 0, 0)])
    );
    assert_eq!(r.set_focus(Some(hidden)), (child2, moved(child2, hidden)));
    assert_eq!(r.state(), (hidden, top1, top1));
}

/// The focus capture's enable block: disabling sends WM_CANCELMODE every time, takes the
/// focus from the window disabled (not from a child of a disabled window), and sends
/// WM_ENABLE on a change; SetFocus refuses a disabled window and a child of one.
#[test]
fn the_enable_block() {
    let mut r = setup(false);
    let (top1, child1, child2) = (r.top1, r.child1, r.child2);
    r.set_focus(Some(child1));
    assert_eq!(
        r.enable(child1, false),
        (
            false,
            vec![
                (child1, WM_CANCELMODE, 0, 0),
                (child1, WM_KILLFOCUS, 0, 0),
                (child1, WM_ENABLE, 0, 0)
            ]
        )
    );
    assert_eq!(r.state(), (0, top1, top1));
    assert_eq!(
        r.enable(child1, false),
        (true, vec![(child1, WM_CANCELMODE, 0, 0)])
    );
    assert_eq!(r.set_focus(Some(child1)), (0, vec![]));
    assert_eq!(
        r.enable(child1, true),
        (true, vec![(child1, WM_ENABLE, 1, 0)])
    );
    assert_eq!(r.enable(child1, true), (false, vec![]));
    assert_eq!(
        r.set_focus(Some(child2)),
        (0, vec![(child2, WM_SETFOCUS, 0, 0)])
    );
    assert_eq!(
        r.enable(top1, false),
        (
            false,
            vec![(top1, WM_CANCELMODE, 0, 0), (top1, WM_ENABLE, 0, 0)]
        )
    );
    assert_eq!(r.state(), (child2, top1, top1));
    assert_eq!(r.set_focus(Some(child2)), (0, vec![]));
    assert_eq!(r.state(), (child2, top1, top1));
    assert_eq!(r.enable(top1, true), (true, vec![(top1, WM_ENABLE, 1, 0)]));
}

/// The focus capture's active block: SetActiveWindow deactivates the active window and
/// activates the other (each one's WM_NCACTIVATE, then its WM_ACTIVATE naming the other), and
/// the default procedure's WM_ACTIVATE moves the focus; the window active already and a child
/// change nothing; a disabled window is activated and given the focus all the same.
#[test]
fn the_active_block() {
    let mut r = setup(true);
    let (top1, top2, child1) = (r.top1, r.top2, r.child1);
    let switch = |from: Hwnd, to: Hwnd| {
        vec![
            (from, WM_NCACTIVATE, 0, 0),
            (from, WM_ACTIVATE, WA_INACTIVE, to as i32),
            (to, WM_NCACTIVATE, 1, 0),
            (to, WM_ACTIVATE, WA_ACTIVE, from as i32),
            (from, WM_KILLFOCUS, to, 0),
            (to, WM_SETFOCUS, from, 0),
        ]
    };
    assert_eq!(r.set_active(top2), (top1, switch(top1, top2)));
    assert_eq!(r.state(), (top2, top2, top2));
    assert_eq!(r.set_active(top1), (top2, switch(top2, top1)));
    assert_eq!(r.set_active(top1), (top1, vec![]));
    assert_eq!(r.set_active(child1), (top1, vec![]));
    assert_eq!(r.state(), (top1, top1, top1));
    r.enable(top2, false);
    assert_eq!(r.set_active(top2), (top1, switch(top1, top2)));
    assert_eq!(r.state(), (top2, top2, top2));
}

/// The focus capture's destroy block: destroying the focused child moves the focus to its
/// parent; destroying the active window, with top2 shown above it, deactivates the thread —
/// its WM_NCACTIVATE and WM_ACTIVATE naming no window, WM_ACTIVATEAPP to it and then to top2,
/// the focus taken — and leaves no active or foreground window.
#[test]
fn the_destroy_block() {
    let mut r = setup(true);
    let (top1, top2, child1, child2) = (r.top1, r.top2, r.child1, r.child2);
    r.set_focus(Some(child1));
    assert_eq!(
        r.destroy(child1),
        vec![
            (child1, WM_KILLFOCUS, top1, 0),
            (top1, WM_SETFOCUS, child1, 0)
        ]
    );
    assert_eq!(r.state(), (top1, top1, top1));
    r.set_focus(Some(child2));
    assert_eq!(
        r.destroy(top1),
        vec![
            (top1, WM_NCACTIVATE, 0, 0),
            (top1, WM_ACTIVATE, WA_INACTIVE, 0),
            (top1, WM_ACTIVATEAPP, 0, 0),
            (top2, WM_ACTIVATEAPP, 0, 0),
            (child2, WM_KILLFOCUS, 0, 0),
        ]
    );
    assert_eq!(r.state(), (0, 0, 0));
}

/// SetFocus to a child of an inactive top-level window activates that window first; the
/// default WM_ACTIVATE then leaves the focus inside it, where SetFocus put it.
#[test]
fn the_focus_into_an_inactive_window_activates_it() {
    let mut r = setup(true);
    let (top1, top2, child1) = (r.top1, r.top2, r.child1);
    r.set_active(top2);
    assert_eq!(r.state(), (top2, top2, top2));
    let (had, records) = r.set_focus(Some(child1));
    assert_eq!(had, top2);
    assert!(records.contains(&(top1, WM_ACTIVATE, WA_ACTIVE, top2 as i32)));
    assert_eq!(
        records.last(),
        Some(&(child1, WM_SETFOCUS, top2, 0)),
        "{records:?}"
    );
    assert_eq!(r.state(), (child1, top1, top1));
}

/// The dialog2 radioclick block's SetForegroundWindow on a shown dialog: a shown window that is
/// not active yet is activated and its thread made the foreground one, the activation's messages
/// queued for that thread as Windows 2000 hands another thread's activation to it, and the call
/// answers TRUE without waiting on any answer; the window the foreground already has active answers
/// TRUE at once, sending nothing.
#[test]
fn set_foreground_window_on_a_shown_dialog_answers_without_a_round_trip() {
    let mut r = setup(true);
    let (top1, top2) = (r.top1, r.top2);
    // top2 shown without activation: SetForegroundWindow activates it.
    let id = r.id(top2);
    let WindowManager {
        windows, classes, ..
    } = &mut *r.m;
    assert!(set_foreground_window(
        &mut QueueSession::new(windows, classes),
        r.t,
        id
    ));
    let records = r.settle();
    assert!(records.contains(&(top1, WM_NCACTIVATE, 0, 0)));
    assert!(records.contains(&(top1, WM_ACTIVATE, WA_INACTIVE, top2 as i32)));
    assert!(records.contains(&(top2, WM_NCACTIVATE, 1, 0)));
    assert!(records.contains(&(top2, WM_ACTIVATE, WA_ACTIVE, top1 as i32)));
    assert_eq!(r.state(), (top2, top2, top2));
    // The dialog the foreground already has active: TRUE at once, nothing sent, no answer waited
    // for.
    let id = r.id(top2);
    let WindowManager {
        windows, classes, ..
    } = &mut *r.m;
    assert!(set_foreground_window(
        &mut QueueSession::new(windows, classes),
        r.t,
        id
    ));
    assert_eq!(r.settle(), [], "nothing to send");
    assert_eq!(r.state(), (top2, top2, top2));
}

/// Hiding the active window activates the next one below it; SetForegroundWindow from another
/// process's thread is refused while this one has the foreground.
#[test]
fn hiding_and_the_foreground_rule() {
    let mut r = setup(true);
    let (top1, top2) = (r.top1, r.top2);
    // top2 is above top1: activate it, so top1 is below.
    r.set_active(top2);
    WindowManager::show_window(
        &mut QueueSession::new(&mut r.m.windows, &mut r.m.classes),
        top2,
        SW_HIDE,
    )
    .unwrap();
    r.settle();
    assert_eq!(r.state(), (top1, top1, top1));
    let other = thread_of(r.m, 2, 0x200, OTHER_OWNER);
    let id = r.id(top1);
    let WindowManager {
        windows, classes, ..
    } = &mut *r.m;
    assert!(!set_foreground_window(
        &mut QueueSession::new(windows, classes),
        other,
        id
    ));
}

/// The wintree capture's popup block: the last active window an owner's links answer
/// (GetLastActivePopup) is the owner until a window it owns is activated, then each owned
/// pop-up activated or the owner again; a pop-up's own is itself; the active pop-up hidden or
/// destroyed gives it back to the owner.
#[test]
fn the_last_active_popup() {
    let (m, atom) = manager();
    let t = thread(m, 1, 0x100);
    let style = WS_POPUP | WS_CAPTION;
    let owner = window_at(m, atom, t, style, 0, 40, 40, 320, 240);
    let mut r = Rig {
        m,
        t,
        top1: owner,
        top2: 0,
        child1: 0,
        child2: 0,
        hidden: 0,
    };
    let last = |r: &Rig, window: Hwnd| r.m.windows.window_links(r.id(window)).last_active;
    WindowManager::show_window(
        &mut QueueSession::new(&mut r.m.windows, &mut r.m.classes),
        owner,
        SW_SHOW,
    )
    .unwrap();
    r.settle();
    assert_eq!(last(&r, owner), owner);
    let p1 = window_at(r.m, atom, t, style, owner, 60, 60, 200, 120);
    assert_eq!(
        last(&r, owner),
        owner,
        "a pop-up made hidden is not activated"
    );
    WindowManager::show_window(
        &mut QueueSession::new(&mut r.m.windows, &mut r.m.classes),
        p1,
        SW_SHOW,
    )
    .unwrap();
    r.settle();
    assert_eq!(last(&r, owner), p1);
    let p2 = window_at(r.m, atom, t, style, owner, 80, 80, 200, 120);
    WindowManager::show_window(
        &mut QueueSession::new(&mut r.m.windows, &mut r.m.classes),
        p2,
        SW_SHOW,
    )
    .unwrap();
    r.settle();
    assert_eq!(last(&r, owner), p2);
    assert_eq!(last(&r, p1), p1, "a top-level window starts as its own");
    r.set_active(owner);
    assert_eq!(last(&r, owner), owner);
    r.set_active(p1);
    assert_eq!(last(&r, owner), p1);
    WindowManager::show_window(
        &mut QueueSession::new(&mut r.m.windows, &mut r.m.classes),
        p1,
        SW_HIDE,
    )
    .unwrap();
    r.settle();
    assert_eq!(r.state().1, owner, "the owner is activated");
    assert_eq!(last(&r, owner), owner);
    WindowManager::show_window(
        &mut QueueSession::new(&mut r.m.windows, &mut r.m.classes),
        p1,
        SW_SHOW,
    )
    .unwrap();
    r.settle();
    assert_eq!(last(&r, owner), p1);
    r.destroy(p1);
    assert_eq!(last(&r, owner), owner);
    r.destroy(p2);
    assert_eq!(last(&r, owner), owner);
}

/// A session over the window manager's lock whose sends let the lock go, as a send that calls
/// back to user mode will, and run `during` on the manager through another hold meanwhile: the
/// window procedure, or another thread.
struct Unlocking<'a, F: FnMut(&mut WindowManager, WindowId, u32)> {
    guard: Locked<'a>,
    lock: &'a ShortLock<WindowManager>,
    during: F,
}

impl<F: FnMut(&mut WindowManager, WindowId, u32)> Session for Unlocking<'_, F> {
    fn parts(&mut self) -> (&mut Windows, &mut crate::win32k::class::Registry) {
        self.guard.parts()
    }

    fn send(&mut self, target: WindowId, message: &mut Message) -> i32 {
        let (lock, during) = (self.lock, &mut self.during);
        self.guard
            .unlocked(|passive| during(&mut lock.lock(passive), target, message.message));
        0
    }
}

/// EnableWindow's decision on a window destroyed while its WM_CANCELMODE runs, the lock let go:
/// the decision reads the registry again after the send, finds the window gone, and stops.
#[test]
fn a_window_destroyed_during_an_unlocked_send_stops_the_decision() {
    let mut lock = Box::<ShortLock<WindowManager>>::new_uninit();
    // SAFETY: the box is valid and aligned, the lock's final address; `write_empty` writes a
    // whole window manager at the address it is handed, and takes no lock.
    unsafe { ShortLock::write_in_place(lock.as_mut_ptr(), WindowManager::write_empty) };
    // SAFETY: written whole just above.
    let lock = unsafe { lock.assume_init() };
    let mut passive = crate::level::passive_for_test();
    let mut guard = lock.lock(&mut passive);
    guard
        .boot_desktop(
            DESKTOP,
            rtl::gdi::Rect {
                left: 0,
                top: 0,
                right: 640,
                bottom: 480,
            },
        )
        .unwrap();
    let atom = register(&mut guard, OWNER);
    let t = thread(&mut guard, 1, 0x10);
    let h = popup(&mut guard, atom, t);
    let id = guard.windows.window_from_handle(h).unwrap();
    let mut sent = Vec::new();
    let mut session = Unlocking {
        guard,
        lock: &lock,
        during: |m: &mut WindowManager, target, message| {
            sent.push(message);
            if message == WM_CANCELMODE {
                let WindowManager {
                    windows, classes, ..
                } = m;
                let session = &mut QueueSession::new(windows, classes);
                assert_eq!(Windows::destroy_window(session, t, target), Ok(true));
            }
        },
    };
    assert!(!enable_window(&mut session, id, false));
    assert!(!session.windows().is_live(id));
    drop(session);
    assert_eq!(sent, [WM_CANCELMODE]);
    assert!(lock.is_free());
}
