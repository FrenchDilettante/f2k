// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! Focus, enabling and activation: each thread's queue's focus window and active window, the
//! foreground thread, and the decisions that move them — SetFocus, SetActiveWindow,
//! SetForegroundWindow, EnableWindow, the activation the show, position and destroy paths ask for
//! ([`Session::activate`]), and the focus check of the destroy cascade ([`Session::check_focus`]).
//! The mouse capture is each thread's too: SetCapture and ReleaseCapture ([`set_capture`]); where
//! the mouse's messages go is [`super::mouse`]'s.
//!
//! The state lives in the window registry's thread records ([`super::window::Thread`]'s `active`
//! and `focus`, one queue a thread: F2K shares no input state between threads yet) and in the
//! registry's foreground thread ([`Windows::foreground_thread`]); the foreground window is that
//! thread's active window, as Windows 2000's is its foreground queue's.
//!
//! Activation ([`activate_this`]) moves a thread's active window: the window losing it is sent
//! WM_NCACTIVATE (FALSE) and WM_ACTIVATE (WA_INACTIVE, the window gaining it), the window gaining
//! it comes to the top of the z-order and is sent WM_NCACTIVATE (TRUE) and WM_ACTIVATE (WA_ACTIVE,
//! the window losing it). A thread that gains its first active window, or loses its last, sends
//! its top-level windows WM_ACTIVATEAPP; one that loses it loses its focus too (WM_KILLFOCUS to
//! NULL), in that order (the focus capture's destroy block). Activation itself does not move the
//! focus to the window: the default window procedure's WM_ACTIVATE does, as its documentation
//! gives it ([`activate_focus`]), and without the checks SetFocus makes — the focus capture shows a
//! disabled window activated and given the focus that SetFocus would refuse it.
//!
//! The focus moves ([`move_focus`]) with WM_KILLFOCUS to the window losing it (wParam the window
//! gaining it) and WM_SETFOCUS to the window gaining it (wParam the window losing it). SetFocus
//! ([`set_focus`]) refuses a window that is disabled or has a disabled ancestor, and activates the
//! window's top-level window first when it is not the active one.
//!
//! The messages go through the session: a window of the calling thread's own is called back, its
//! procedure running inside the decision ([`super::queue`]); another thread's window has them sent
//! to its thread, the decision waiting for the answer, except the activation's, which Windows 2000
//! hands that thread as an event: [`activate_this`] has them queued for it, not waited for
//! ([`Session::queue_for`]). So what the default procedure does with WM_ACTIVATE (the focus to the
//! window, through [`call_hwnd_lock`]'s routine, a nested decision) happens inside the activation,
//! as on Windows 2000.
//!
//! WM_NCACTIVATE (FALSE) answered FALSE vetoes the deactivation, as Windows 2000's
//! xxxActivateThisWindow and xxxDeactivate stop there (the focus capture's ncactivate block): a
//! window of the deciding thread's own keeps the activation, SetActiveWindow answering the active
//! window and SetForegroundWindow FALSE; another thread's window, whose messages are queued,
//! stops its own thread's deactivation when its answer comes ([`deactivation_vetoed`]: the rest
//! of the deactivation's messages dropped, the thread's active window and focus given back), the
//! deciding thread's activation going on. A window active in its thread again made the
//! foreground then is sent WM_NCACTIVATE (TRUE) alone ([`foreground_to`]).
//!
//! The services, user32's calls (F2K's argument lists, see [`crate::win32k`]; Windows 2000's
//! numbers):
//!
//! - NtUserSetFocus (0x11F0) and NtUserSetActiveWindow (0x11E4): the window (0 for none), the
//!   window that had the focus or was active through the last pointer;
//! - NtUserSetCapture (0x11E6): the window (0 for none, ReleaseCapture's), the window that had the
//!   capture through the last pointer;
//! - NtUserGetForegroundWindow (0x1189): the foreground window through its pointer;
//! - NtUserGetThreadState (0x11A3): the calling thread's focus, active or capture window, or the
//!   cursor's place or shape, by rtl::user's THREAD_STATE_* routine;
//! - NtUserCallHwndParamLock (0x1135): EnableWindow, DefWindowProc's WM_SETREDRAW and its
//!   WM_WINDOWPOSCHANGING clamp, by rtl::user's HWND_PARAM_LOCK_* routine;
//! - NtUserCallHwndLock's SetForegroundWindow and DefWindowProc's WM_ACTIVATE routines
//!   ([`call_hwnd_lock`], through [`super::paint`]'s service, which serves the others).

use rtl::user::{
    WA_ACTIVE,
    WA_INACTIVE,
    WM_ACTIVATE,
    WM_ACTIVATEAPP,
    WM_CANCELMODE,
    WM_ENABLE,
    WM_KILLFOCUS,
    WM_NCACTIVATE,
    WM_SETFOCUS,
    WS_CHILD,
    WS_DISABLED,
    WS_MINIMIZE,
    WS_VISIBLE,
};
use rtl::window::{SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE};

use super::window::{
    Activate,
    InsertAfter,
    LResult,
    Message,
    Payload,
    Session,
    WParam,
    WindowId,
    Windows,
};
use crate::sched::thread::ThreadId;

// --- The state's reads ---------------------------------------------------------------------------

/// The thread's focus window.
pub fn focus_window(windows: &Windows, thread: ThreadId) -> Option<WindowId> {
    windows.thread(thread).focus.filter(|&w| windows.is_live(w))
}

/// The thread's active window.
pub fn active_window(windows: &Windows, thread: ThreadId) -> Option<WindowId> {
    windows
        .thread(thread)
        .active
        .filter(|&w| windows.is_live(w))
}

/// The foreground window: the foreground thread's active window.
pub fn foreground_window(windows: &Windows) -> Option<WindowId> {
    let thread = windows.foreground_thread?;
    windows
        .thread(thread)
        .live
        .then(|| active_window(windows, thread))
        .flatten()
}

/// The handle of a window, 0 for none: what a message's wParam or lParam names it by.
fn handle(windows: &Windows, window: Option<WindowId>) -> u32 {
    window
        .filter(|&w| windows.is_live(w))
        .map_or(0, |w| windows.handle_of(w))
}

/// The top-level window `window` belongs to: itself, or the parent its chain of child windows ends
/// at.
fn top_level(windows: &Windows, window: WindowId) -> WindowId {
    let mut top = window;
    while windows.window_style(top) & WS_CHILD != 0 {
        match windows.parent_of(top) {
            Some(parent) => top = parent,
            None => break,
        }
    }
    top
}

/// Whether `window` is `ancestor` or one of its descendants.
fn is_within(windows: &Windows, window: WindowId, ancestor: WindowId) -> bool {
    let mut current = Some(window);
    while let Some(w) = current {
        if w == ancestor {
            return true;
        }
        current = windows.parent_of(w);
    }
    false
}

/// A message with no payload sent to `target`; its answer.
fn send(
    s: &mut dyn Session,
    target: WindowId,
    message: u32,
    wparam: WParam,
    lparam: u32,
) -> LResult {
    s.send(
        target,
        &mut Message {
            message,
            wparam,
            lparam: lparam as i32,
            payload: Payload::None,
        },
    )
}

// --- The focus -----------------------------------------------------------------------------------

/// Move the thread's focus to `new` (none: no window has it), unchecked: WM_KILLFOCUS to the
/// window that had it, then WM_SETFOCUS to `new`. Nothing when the focus is there already.
pub fn move_focus(s: &mut dyn Session, thread: ThreadId, new: Option<WindowId>) {
    let windows = s.windows();
    let old = focus_window(windows, thread);
    if old == new {
        return;
    }
    windows.thread_mut(thread).focus = new;
    if let Some(old) = old {
        let to = handle(windows, new);
        send(s, old, WM_KILLFOCUS, to, 0);
    }
    let windows = s.windows();
    if let Some(new) = new {
        if windows.is_live(new) && windows.thread(thread).focus == Some(new) {
            let from = handle(windows, old);
            send(s, new, WM_SETFOCUS, from, 0);
        }
    }
}

/// SetFocus's decision for the calling thread `caller`: the focus to `target` (none: taken from
/// every window). The answer is the window that had the focus, or none when the call failed: a
/// window of another thread's, or one that is disabled or has a disabled ancestor (the focus
/// capture's enable block: a disabled child, and a child of a disabled top-level window, are both
/// refused, the focus left where it was). The window that has the focus already is answered
/// without a message, once the checks pass. A window whose top-level window is not the thread's
/// active window has it activated first. A hidden window takes the focus (the focus capture).
pub fn set_focus(
    s: &mut dyn Session,
    caller: ThreadId,
    target: Option<WindowId>,
) -> Option<WindowId> {
    let windows = s.windows();
    let previous = focus_window(windows, caller);
    let Some(window) = target else {
        move_focus(s, caller, None);
        return previous;
    };
    let windows = s.windows();
    if windows.window_thread(window) != caller {
        return None;
    }
    let mut current = Some(window);
    while let Some(w) = current {
        if windows.window_style(w) & WS_DISABLED != 0 {
            return None;
        }
        current = (windows.window_style(w) & WS_CHILD != 0)
            .then(|| windows.parent_of(w))
            .flatten();
    }
    if previous == Some(window) {
        return previous;
    }
    let top = top_level(windows, window);
    if active_window(windows, caller) != Some(top) {
        activate_this(s, caller, Some(top));
        let windows = s.windows();
        if !windows.is_live(window) || active_window(windows, caller) != Some(top) {
            return None;
        }
    }
    move_focus(s, caller, Some(window));
    previous
}

/// The default window procedure's WM_ACTIVATE for a window being activated: the focus to it, when
/// it is still its thread's active window, is not minimized, and neither it nor one of its
/// descendants has the focus already. No enabled check (see the module notes).
pub fn activate_focus(s: &mut dyn Session, window: WindowId) {
    let windows = s.windows();
    let thread = windows.window_thread(window);
    if active_window(windows, thread) != Some(window)
        || windows.window_style(window) & WS_MINIMIZE != 0
    {
        return;
    }
    if focus_window(windows, thread).is_some_and(|f| is_within(windows, f, window)) {
        return;
    }
    move_focus(s, thread, Some(window));
}

/// The destroy cascade's focus check of `window`, before its WM_DESTROY and after its children's:
/// when it has its thread's focus, the focus goes to its parent (a child window, as SetFocus
/// would move it there: the focus capture's destroy block) or to no window (a top-level window).
pub fn check_focus(s: &mut dyn Session, window: WindowId) {
    let windows = s.windows();
    let thread = windows.window_thread(window);
    if focus_window(windows, thread) != Some(window) {
        return;
    }
    let parent = windows.parent_of(window);
    match parent {
        Some(parent) if windows.window_style(window) & WS_CHILD != 0 => {
            set_focus(s, thread, Some(parent));
        }
        _ => move_focus(s, thread, None),
    }
}

// --- Enabling ------------------------------------------------------------------------------------

/// EnableWindow's decision: whether `window` was disabled before. Disabling sends WM_CANCELMODE
/// first, whatever the state; a window that has its thread's focus loses it (to no window; the
/// focus inside a disabled ancestor stays); a window that was enabled is marked WS_DISABLED and
/// sent WM_ENABLE (FALSE). Enabling a disabled window clears the mark and sends WM_ENABLE (TRUE).
/// Nothing else is sent (the focus capture's enable block).
pub fn enable_window(s: &mut dyn Session, window: WindowId, enable: bool) -> bool {
    let windows = s.windows();
    let was_disabled = windows.window_style(window) & WS_DISABLED != 0;
    if enable {
        if was_disabled {
            windows.set_disabled(window, false);
            send(s, window, WM_ENABLE, 1, 0);
        }
        return was_disabled;
    }
    send(s, window, WM_CANCELMODE, 0, 0);
    let windows = s.windows();
    if !windows.is_live(window) {
        return was_disabled;
    }
    let thread = windows.window_thread(window);
    if focus_window(windows, thread) == Some(window) {
        move_focus(s, thread, None);
    }
    let windows = s.windows();
    if !was_disabled && windows.is_live(window) {
        windows.set_disabled(window, true);
        send(s, window, WM_ENABLE, 0, 0);
    }
    was_disabled
}

// --- Activation ----------------------------------------------------------------------------------

/// WM_ACTIVATE's wParam: the state in the low word, whether the window is minimized in the high.
fn activate_wparam(windows: &Windows, window: WindowId, state: u32) -> WParam {
    let minimized = (windows.window_style(window) & WS_MINIMIZE != 0) as u32;
    state | minimized << 16
}

/// WM_ACTIVATEAPP (`active`) to each top-level window of the thread's, `first` before the others,
/// the others in z-order. Its lParam names the other thread: 0, as F2K does not name it yet.
fn activate_app(s: &mut dyn Session, thread: ThreadId, first: WindowId, active: bool) {
    send(s, first, WM_ACTIVATEAPP, active as u32, 0);
    let windows = s.windows();
    let Some(desktop) = windows.thread_desktop_window(thread) else {
        return;
    };
    let mut current = windows.first_child(desktop);
    while let Some(w) = current {
        let windows = s.windows();
        // Read before the send, which may let the lock go: the list is the registry's.
        current = windows.next_sibling(w);
        if w != first && windows.window_thread(w) == thread {
            send(s, w, WM_ACTIVATEAPP, active as u32, 0);
        }
    }
}

/// Make `new` the thread's active window (none: the thread has none), as Windows 2000's
/// activation of a window does (see the module notes for the messages). False when `new` is gone.
/// The messages to another thread's windows are queued for it, not waited for
/// ([`Session::queue_for`]): Windows 2000 hands another thread's activation to that thread.
pub fn activate_this(s: &mut dyn Session, thread: ThreadId, new: Option<WindowId>) -> bool {
    let outer = s.queue_for(Some(thread));
    let activated = activate_this_queued(s, thread, new);
    s.queue_for(outer);
    activated
}

/// [`activate_this`]'s work.
fn activate_this_queued(s: &mut dyn Session, thread: ThreadId, new: Option<WindowId>) -> bool {
    let windows = s.windows();
    if new.is_some_and(|w| !windows.is_live(w)) {
        return false;
    }
    let old = active_window(windows, thread);
    if old == new {
        return true;
    }
    if let Some(old) = old {
        // A FALSE answer keeps the activation where it is (another thread's queued message is
        // answered as the default procedure answers: its veto comes when the thread answers,
        // [`deactivation_vetoed`]).
        if send(s, old, WM_NCACTIVATE, 0, 0) == 0 {
            return false;
        }
        let windows = s.windows();
        let wparam = activate_wparam(windows, old, WA_INACTIVE);
        let other = handle(windows, new);
        send(s, old, WM_ACTIVATE, wparam, other);
    }
    let windows = s.windows();
    {
        let t = windows.thread_mut(thread);
        t.active_prev = old;
        t.active = new;
        if new.is_none() {
            t.deactivated_focus = t.focus;
        }
    }
    let Some(new) = new else {
        if let Some(old) = old {
            activate_app(s, thread, old, false);
        }
        move_focus(s, thread, None);
        return true;
    };
    let windows = s.windows();
    windows.note_active(new);
    if old.is_none() {
        activate_app(s, thread, new, true);
    }
    // The window comes to the top of the z-order.
    let _ = Windows::set_window_pos(
        s,
        new,
        InsertAfter::Top,
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
    );
    let windows = s.windows();
    if !windows.is_live(new) || windows.thread(thread).active != Some(new) {
        return false;
    }
    send(s, new, WM_NCACTIVATE, 1, 0);
    let windows = s.windows();
    let wparam = activate_wparam(windows, new, WA_ACTIVE);
    let other = handle(windows, old);
    send(s, new, WM_ACTIVATE, wparam, other);
    true
}

/// Whether `thread` may take the foreground: no thread has it, it has it, the thread that has it
/// is gone, or that thread is of the same process (SetForegroundWindow's documented conditions, as
/// far as F2K has them: there is no input yet to have received last, nor a process that started
/// another as the foreground one).
fn may_take_foreground(windows: &Windows, thread: ThreadId) -> bool {
    match windows.foreground_thread {
        None => true,
        Some(f) => {
            f == thread
                || !windows.thread(f).live
                || windows.thread(f).process == windows.thread(thread).process
        }
    }
}

/// The foreground to `thread`, when it may take it: the thread that had it loses its active
/// window.
fn take_foreground(s: &mut dyn Session, thread: ThreadId) -> bool {
    let windows = s.windows();
    if !may_take_foreground(windows, thread) {
        return false;
    }
    if let Some(f) = windows.foreground_thread {
        if f != thread && windows.thread(f).live {
            activate_this(s, f, None);
        }
    }
    let windows = s.windows();
    windows.foreground_thread = Some(thread);
    true
}

/// The next top-level window after `window` in the z-order that can be activated: visible and
/// enabled. The windows above it are not looked at (the focus capture: a window shown above the
/// active one is not activated when the active one is destroyed).
fn next_top_window(windows: &Windows, window: WindowId) -> Option<WindowId> {
    let mut current = windows.next_sibling(window);
    while let Some(w) = current {
        let style = windows.window_style(w);
        if style & WS_VISIBLE != 0 && style & (WS_DISABLED | WS_CHILD) == 0 {
            return Some(w);
        }
        current = windows.next_sibling(w);
    }
    None
}

/// The activation the show, position and destroy paths ask for ([`Session::activate`]), on the
/// window's thread. [`Activate::Try`] activates a visible top-level window, and takes the
/// foreground for its thread when it may. [`Activate::Skip`] activates the next window below it
/// instead ([`next_top_window`]): of the same thread, as the thread's active window; of another
/// thread, by giving that thread the foreground when this one had it, this thread left with no
/// active window; with none, the thread is left with no active window. False when nothing could be
/// activated as asked.
pub fn activate(s: &mut dyn Session, target: WindowId, command: Activate) -> bool {
    let windows = s.windows();
    let thread = windows.window_thread(target);
    match command {
        Activate::Try => {
            let style = windows.window_style(target);
            if style & WS_CHILD != 0 || style & WS_VISIBLE == 0 {
                return false;
            }
            let activated = activate_this(s, thread, Some(target));
            if activated {
                take_foreground(s, thread);
            }
            activated
        }
        Activate::Skip => match next_top_window(windows, target) {
            Some(next) if windows.window_thread(next) == thread => {
                activate_this(s, thread, Some(next))
            }
            Some(next) => {
                let other = windows.window_thread(next);
                let had_foreground = windows.foreground_thread == Some(thread);
                activate_this(s, thread, None);
                let windows = s.windows();
                if had_foreground {
                    windows.foreground_thread = Some(other);
                    activate_this(s, other, Some(next));
                }
                true
            }
            None => activate_this(s, thread, None),
        },
    }
}

/// SetActiveWindow's decision for the calling thread `caller`: the window that was active (none
/// when the call failed). A window of another thread's is refused; a child window activates
/// nothing and answers the active window (the focus capture's active block); a top-level window
/// is activated, disabled or not (the same block), and none deactivates the thread.
pub fn set_active_window(
    s: &mut dyn Session,
    caller: ThreadId,
    target: Option<WindowId>,
) -> Option<WindowId> {
    let windows = s.windows();
    let previous = active_window(windows, caller);
    if let Some(window) = target {
        if windows.window_thread(window) != caller {
            return None;
        }
        if windows.window_style(window) & WS_CHILD != 0 {
            return previous;
        }
    }
    activate_this(s, caller, target);
    previous
}

/// SetForegroundWindow's decision for the calling thread `caller`: the window's top-level window
/// made its thread's active window, and its thread the foreground one; false when the caller may
/// not take the foreground (see [`may_take_foreground`]). A window that is the foreground already
/// is left as it is, in its place in the z-order.
pub fn set_foreground_window(s: &mut dyn Session, caller: ThreadId, window: WindowId) -> bool {
    if !may_take_foreground(s.windows(), caller) {
        return false;
    }
    foreground_to(s, window)
}

/// A click's activation (WM_MOUSEACTIVATE answered MA_ACTIVATE or MA_ACTIVATEANDEAT): the
/// window's top-level window made its thread's active window and its thread the foreground one,
/// as SetForegroundWindow does, the user's input needing no leave.
pub fn activate_by_mouse(s: &mut dyn Session, window: WindowId) -> bool {
    foreground_to(s, window)
}

/// The window's top-level window made its thread's active window, and its thread the foreground
/// one: [`set_foreground_window`]'s, once it may.
fn foreground_to(s: &mut dyn Session, window: WindowId) -> bool {
    let windows = s.windows();
    let top = top_level(windows, window);
    let thread = windows.window_thread(top);
    let becomes = windows.foreground_thread != Some(thread);
    if becomes {
        if let Some(f) = windows.foreground_thread {
            if windows.thread(f).live {
                activate_this(s, f, None);
            }
        }
        let windows = s.windows();
        windows.foreground_thread = Some(thread);
        // A window that kept its thread's activation (its WM_NCACTIVATE's veto) is only drawn
        // active again: WM_NCACTIVATE (TRUE) alone, no WM_ACTIVATEAPP nor WM_ACTIVATE.
        if active_window(windows, thread) == Some(top) {
            let outer = s.queue_for(Some(thread));
            send(s, top, WM_NCACTIVATE, 1, 0);
            s.queue_for(outer);
            return true;
        }
    }
    activate_this(s, thread, Some(top))
}

/// The thread `thread`'s window `window` answered FALSE to the WM_NCACTIVATE (FALSE) another
/// thread's activation queued for it: the thread's deactivation stops there, as Windows 2000's
/// xxxDeactivate, run by the thread itself, stops. The rest of the deactivation's queued
/// messages (WM_ACTIVATE (WA_INACTIVE), WM_ACTIVATEAPP (FALSE), WM_KILLFOCUS) are dropped, and the
/// thread keeps `window` active and its focus where it was, unless it has activated another
/// window since.
pub fn deactivation_vetoed(windows: &mut Windows, thread: ThreadId, window: WindowId) {
    super::queue::drop_deferred_run(windows, thread, |target, message, wparam| match message {
        WM_ACTIVATE => target == Some(window) && wparam & 0xFFFF == WA_INACTIVE,
        WM_ACTIVATEAPP => wparam == 0,
        WM_KILLFOCUS => true,
        _ => false,
    });
    if !windows.is_live(window) || windows.thread(thread).active.is_some() {
        return;
    }
    let focus = windows
        .thread_mut(thread)
        .deactivated_focus
        .take()
        .filter(|&f| windows.is_live(f) && windows.window_thread(f) == thread);
    let t = windows.thread_mut(thread);
    t.active = Some(window);
    if t.focus.is_none() {
        t.focus = focus;
    }
}

// --- The mouse capture ---------------------------------------------------------------------------

/// SetCapture's decision for the calling thread `caller` (ReleaseCapture's with none): the mouse
/// capture to `target`, its messages all going to it ([`super::mouse`]). The answer is the window
/// that had the capture, or none when the call failed: a window of another thread's (Windows 2000's
/// capture is its queue's). The window that loses the capture is sent WM_CAPTURECHANGED, lParam
/// the window gaining it (the mousein capture: SetCapture from the window to the button, back,
/// and ReleaseCapture send it each time, to the window losing the capture); nothing is sent when
/// the capture stays where it is.
pub fn set_capture(
    s: &mut dyn Session,
    caller: ThreadId,
    target: Option<WindowId>,
) -> Option<WindowId> {
    let windows = s.windows();
    if target.is_some_and(|w| windows.window_thread(w) != caller) {
        return None;
    }
    let previous = super::mouse::capture_of(windows, caller);
    windows.thread_mut(caller).capture = target;
    if let Some(old) = previous.filter(|&old| Some(old) != target) {
        let to = handle(windows, target);
        send(s, old, rtl::user::WM_CAPTURECHANGED, 0, to);
    }
    previous
}

// --- The services --------------------------------------------------------------------------------

/// NtUserCallHwndLock's routines served here (rtl::user's HWND_LOCK_*), for [`super::paint`]'s
/// service, on the window `window` and for the calling thread `caller`: SetForegroundWindow
/// (STATUS_ACCESS_DENIED when the caller may not take the foreground, STATUS_UNSUCCESSFUL when a
/// WM_NCACTIVATE vetoed the activation) and the default procedure's
/// WM_ACTIVATE ([`activate_focus`]); none for another routine.
pub fn call_hwnd_lock(
    s: &mut dyn Session,
    caller: ThreadId,
    window: WindowId,
    routine: u32,
) -> Option<Result<(), crate::status::NtStatus>> {
    use rtl::user::{HWND_LOCK_ACTIVATE_FOCUS, HWND_LOCK_SET_FOREGROUND_WINDOW};
    match routine {
        // A caller that may not take the foreground is refused with an error; an activation a
        // window's WM_NCACTIVATE vetoed answers FALSE and leaves the last error alone (the focus
        // capture's ncactivate block), which STATUS_UNSUCCESSFUL tells user32.
        HWND_LOCK_SET_FOREGROUND_WINDOW => Some(if !may_take_foreground(s.windows(), caller) {
            Err(crate::status::STATUS_ACCESS_DENIED)
        } else if foreground_to(s, window) {
            Ok(())
        } else {
            Err(crate::status::STATUS_UNSUCCESSFUL)
        }),
        HWND_LOCK_ACTIVATE_FOCUS => {
            activate_focus(s, window);
            Some(Ok(()))
        }
        _ => None,
    }
}

#[cfg(target_arch = "x86")]
mod services {
    use rtl::user::{
        HWND_PARAM_LOCK_ENABLE_WINDOW,
        HWND_PARAM_LOCK_SET_REDRAW,
        HWND_PARAM_LOCK_SHOW_OWNED_POPUPS,
        HWND_PARAM_LOCK_WINDOW_POS_CHANGING,
        THREAD_STATE_ACTIVE_WINDOW,
        THREAD_STATE_CAPTURE_WINDOW,
        THREAD_STATE_CURSOR,
        THREAD_STATE_CURSOR_POS,
        THREAD_STATE_EXTRA_INFO,
        THREAD_STATE_FOCUS_WINDOW,
        THREAD_STATE_MESSAGE_POS,
        THREAD_STATE_MESSAGE_TIME,
    };

    use super::*;
    use crate::nt::call::{Handle, NtCall, NtResult, UserPtr};
    use crate::status::*;
    use crate::win32k::queue::{self, with_manager, with_session};
    use crate::win32k::winsta::gui_thread;

    /// The window a handle names, none for 0; STATUS_INVALID_HANDLE for a handle naming no window.
    fn optional_window(windows: &Windows, handle: Handle) -> Result<Option<WindowId>, NtStatus> {
        match handle.raw() {
            0 => Ok(None),
            raw => windows
                .window_from_handle(raw)
                .map(Some)
                .ok_or(STATUS_INVALID_HANDLE),
        }
    }

    /// NtUserSetFocus(Window, Previous): [`set_focus`]; the window that had the focus (0 for
    /// none, or for a refusal) into `previous`, written once the lock is let go.
    pub fn set_focus(call: &mut NtCall, window: Handle, previous: UserPtr<u32>) -> NtResult {
        let caller = gui_thread(call)?.thread;
        let answer = with_session(call.passive(), |s| {
            let target = optional_window(s.windows(), window)?;
            let had = super::set_focus(s, caller, target);
            Ok::<_, NtStatus>(handle(s.windows(), had))
        })?;
        previous.write(answer)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserSetActiveWindow(Window, Previous): [`set_active_window`]; the window that was active
    /// (0 for none, or for a refusal) into `previous`.
    pub fn set_active_window(
        call: &mut NtCall,
        window: Handle,
        previous: UserPtr<u32>,
    ) -> NtResult {
        let caller = gui_thread(call)?.thread;
        let answer = with_session(call.passive(), |s| {
            let target = optional_window(s.windows(), window)?;
            let had = super::set_active_window(s, caller, target);
            Ok::<_, NtStatus>(handle(s.windows(), had))
        })?;
        previous.write(answer)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserSetCapture(Window, Previous): [`set_capture`] (0: ReleaseCapture's); the window that
    /// had the capture (0 for none, or for a refusal) into `previous`.
    pub fn set_capture_service(
        call: &mut NtCall,
        window: Handle,
        previous: UserPtr<u32>,
    ) -> NtResult {
        let caller = gui_thread(call)?.thread;
        let answer = with_session(call.passive(), |s| {
            let target = optional_window(s.windows(), window)?;
            let had = super::set_capture(s, caller, target);
            Ok::<_, NtStatus>(handle(s.windows(), had))
        })?;
        previous.write(answer)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserGetForegroundWindow(Window): the foreground window (0 for none) into `window`.
    pub fn get_foreground_window(call: &mut NtCall, window: UserPtr<u32>) -> NtResult {
        gui_thread(call)?;
        let answer = with_manager(call.passive(), |m| {
            handle(&m.windows, foreground_window(&m.windows))
        });
        window.write(answer)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserGetThreadState(Routine, Result): the calling thread's focus, active or capture window
    /// (0 for none), the time, the position or the extra information of the last message its reads
    /// retrieved (`crate::win32k::queue::message_time`, `message_pos`, `message_extra_info`), or
    /// the cursor's place (x in the low word, y in the high) or its queue's cursor
    /// ([`crate::win32k::mouse`]), into `result`; STATUS_INVALID_PARAMETER for another routine.
    pub fn get_thread_state(call: &mut NtCall, routine: u32, result: UserPtr<u32>) -> NtResult {
        let caller = gui_thread(call)?.thread;
        let screen = crate::win32k::display::screen_rect();
        let answer = with_manager(call.passive(), |m| {
            let window = match routine {
                THREAD_STATE_FOCUS_WINDOW => focus_window(&m.windows, caller),
                THREAD_STATE_ACTIVE_WINDOW => active_window(&m.windows, caller),
                THREAD_STATE_CAPTURE_WINDOW => crate::win32k::mouse::capture_of(&m.windows, caller),
                THREAD_STATE_CURSOR => {
                    return Ok(crate::win32k::mouse::get_cursor(&m.windows, caller))
                }
                THREAD_STATE_CURSOR_POS => {
                    let at = crate::win32k::mouse::position(&m.windows, screen);
                    return Ok(at.x as u16 as u32 | (at.y as u16 as u32) << 16);
                }
                THREAD_STATE_MESSAGE_TIME => return Ok(queue::message_time(&m.windows, caller)),
                THREAD_STATE_MESSAGE_POS => return Ok(queue::message_pos(&m.windows, caller)),
                THREAD_STATE_EXTRA_INFO => {
                    return Ok(queue::message_extra_info(&m.windows, caller))
                }
                _ => return Err(STATUS_INVALID_PARAMETER),
            };
            Ok(handle(&m.windows, window))
        })?;
        result.write(answer)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserCallHwndParamLock(Window, Param, Routine, Result): EnableWindow ([`enable_window`],
    /// `param` its bEnable): the window's former WS_DISABLED as the style's state byte holds it
    /// into `result` — 8 for a window that was disabled, 0 for one that was not, as Windows 2000's
    /// EnableWindow answers (the focus capture); the default procedure's WM_SETREDRAW
    /// ([`Windows::set_redraw`], `param` its wParam), 0; the default procedure's
    /// WM_WINDOWPOSCHANGING ([`Windows::window_pos_changing`], `param` the WINDOWPOS's address:
    /// read before the lock is taken, its size written back after it is let go; WM_GETMINMAXINFO
    /// goes to the window meanwhile), 0; ShowOwnedPopups ([`Windows::show_owned_popups`], `param`
    /// its fShow), 1; STATUS_INVALID_PARAMETER for another routine.
    pub fn call_hwnd_param_lock(
        call: &mut NtCall,
        window: Handle,
        param: u32,
        routine: u32,
        result: UserPtr<u32>,
    ) -> NtResult {
        gui_thread(call)?;
        if routine == HWND_PARAM_LOCK_WINDOW_POS_CHANGING {
            let at = UserPtr::<rtl::window::WindowPos>::at(param);
            let mut pos = at.read()?;
            let before = (pos.cx, pos.cy);
            with_session(call.passive(), |s| {
                let id = s
                    .windows()
                    .window_from_handle(window.raw())
                    .ok_or(STATUS_INVALID_HANDLE)?;
                Windows::window_pos_changing(s, id, &mut pos);
                Ok::<_, NtStatus>(())
            })?;
            if (pos.cx, pos.cy) != before {
                at.write(pos)?;
            }
            result.write(0)?;
            return Ok(STATUS_SUCCESS);
        }
        if routine == rtl::user::HWND_PARAM_LOCK_VALIDATE_RGN {
            crate::win32k::paint::validate_rgn(call, window, Handle(param))?;
            result.write(0)?;
            return Ok(STATUS_SUCCESS);
        }
        let answer = with_session(call.passive(), |s| {
            let id = s
                .windows()
                .window_from_handle(window.raw())
                .ok_or(STATUS_INVALID_HANDLE)?;
            match routine {
                HWND_PARAM_LOCK_ENABLE_WINDOW => {
                    let was = enable_window(s, id, param != 0);
                    Ok(if was { WS_DISABLED >> 24 } else { 0 })
                }
                HWND_PARAM_LOCK_SET_REDRAW => {
                    s.windows().set_redraw(id, param != 0);
                    Ok(0)
                }
                HWND_PARAM_LOCK_SHOW_OWNED_POPUPS => Windows::show_owned_popups(s, id, param != 0)
                    .map(|_| 1)
                    .map_err(|failure| failure.status()),
                _ => Err(STATUS_INVALID_PARAMETER),
            }
        })?;
        result.write(answer)?;
        Ok(STATUS_SUCCESS)
    }
}

#[cfg(target_arch = "x86")]
pub use services::{
    call_hwnd_param_lock,
    get_foreground_window,
    get_thread_state,
    set_active_window as set_active_window_service,
    set_capture_service,
    set_focus as set_focus_service,
};

// The host builds have no processes and no user memory: the services answer nothing (the host
// tests drive the decisions themselves).
#[cfg(not(target_arch = "x86"))]
mod services {
    use crate::nt::call::{Handle, NtCall, NtResult, UserPtr};
    use crate::status::*;

    pub fn set_focus(_: &mut NtCall, _: Handle, _: UserPtr<u32>) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn set_active_window(_: &mut NtCall, _: Handle, _: UserPtr<u32>) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn set_capture_service(_: &mut NtCall, _: Handle, _: UserPtr<u32>) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn get_foreground_window(_: &mut NtCall, _: UserPtr<u32>) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn get_thread_state(_: &mut NtCall, _: u32, _: UserPtr<u32>) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn call_hwnd_param_lock(
        _: &mut NtCall,
        _: Handle,
        _: u32,
        _: u32,
        _: UserPtr<u32>,
    ) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }
}

#[cfg(not(target_arch = "x86"))]
pub use services::{
    call_hwnd_param_lock,
    get_foreground_window,
    get_thread_state,
    set_active_window as set_active_window_service,
    set_capture_service,
    set_focus as set_focus_service,
};

#[cfg(test)]
mod tests;
