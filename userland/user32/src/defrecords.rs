//! The default window procedure's records of each window ([`crate::defwindow`]): its UI state (the
//! keyboard cues: WM_CHANGEUISTATE, WM_UPDATEUISTATE, WM_QUERYUISTATE) and its icons (WM_SETICON,
//! WM_GETICON), each in a table of the process's that grows with the windows holding one.

use rtl::user::*;
// ERROR_INVALID_HANDLE: the small icon a big one's WM_SETICON makes could not be made.
use rtl::winerror::ERROR_INVALID_HANDLE;

use crate::message::send;
use crate::records::Table;
use crate::{imports, window};

// --- The UI state (the keyboard cues) ------------------------------------------------------------

/// The UI state messages' actions (wParam's low word) and flags (its high word).
pub(crate) const UIS_SET: u32 = 1;
pub(crate) const UIS_CLEAR: u32 = 2;
pub(crate) const UIS_INITIALIZE: u32 = 3;
pub(crate) const UISF_ALL: u32 = 0x7;

/// The windows of this process whose UI state is not the default 0: (window, state), in a table
/// that grows with them ([`crate::records`]; Windows 2000 keeps the state in the window's own
/// structure). DefWindowProc runs in the window's own process, which answers WM_QUERYUISTATE for
/// it; its WM_NCDESTROY drops the record.
pub(crate) static UI_STATES: Table<2> = Table::new();

/// `record` kept in `table` for the window it names; a table out of room first drops the records
/// of windows that are gone (a procedure that never handed its WM_NCDESTROY to DefWindowProc left
/// them). False when the heap has no room for it.
pub(crate) fn keep_record<const W: usize>(table: &Table<W>, record: [usize; W]) -> bool {
    table.with(|records| {
        if records.get(record[0]).is_none() && records.len() == records.capacity() {
            records.retain(|kept| window::is_window_alive(kept[0]));
        }
        records.set(record)
    })
}

/// The window's UI state (WM_QUERYUISTATE's answer): 0 unless WM_UPDATEUISTATE set a flag.
pub(crate) fn ui_state(window: usize) -> u32 {
    UI_STATES
        .with(|states| states.get(window))
        .map_or(0, |[_, state]| state as u32)
}

/// The window's UI state set to `state` (0, the default, kept as no record). Without room for its
/// record the state stays the default.
pub(crate) fn set_ui_state(window: usize, state: u32) {
    if state == 0 {
        forget_ui_state(window);
    } else {
        let _ = keep_record(&UI_STATES, [window, state as usize]);
    }
}

/// The window's UI state forgotten as it goes (its handle may name another window later).
pub(crate) fn forget_ui_state(window: usize) {
    let _ = UI_STATES.with(|states| states.take(window));
}

/// `state` after WM_UPDATEUISTATE's `wparam`: UIS_SET sets the flags, UIS_CLEAR clears them, and so
/// does UIS_INITIALIZE (menus `cues`: after UIS_INITIALIZE of UISF_HIDEACCEL the window answers 0,
/// no keyboard input having come, the keyboard cues off; inferred from that one capture).
pub(crate) fn ui_state_after(state: u32, wparam: u32) -> u32 {
    let flags = (wparam >> 16) & UISF_ALL;
    match wparam & 0xFFFF {
        UIS_SET => state | flags,
        UIS_CLEAR | UIS_INITIALIZE => state & !flags,
        _ => state,
    }
}

/// DefWindowProc's WM_CHANGEUISTATE: a child hands it to its parent; a top-level window whose state
/// it changes sends itself WM_UPDATEUISTATE.
pub(crate) fn change_ui_state(window: usize, wparam: u32) {
    let style = window::style_of(window).unwrap_or(0);
    if style & WS_CHILD != 0 {
        if let Ok(links) = window::links(window) {
            if links.parent != 0 {
                let _ = send(links.parent as usize, WM_CHANGEUISTATE, wparam, 0);
                return;
            }
        }
    }
    if ui_state_after(ui_state(window), wparam) != ui_state(window) {
        let _ = send(window, WM_UPDATEUISTATE, wparam, 0);
    }
}

/// DefWindowProc's WM_UPDATEUISTATE: the window's state changed, then the message sent on to each
/// of its children.
pub(crate) fn update_ui_state(window: usize, wparam: u32) {
    set_ui_state(window, ui_state_after(ui_state(window), wparam));
    let mut child = window::links(window).map_or(0, |l| l.child as usize);
    while child != 0 {
        let _ = send(child, WM_UPDATEUISTATE, wparam, 0);
        child = window::links(child).map_or(0, |l| l.next as usize);
    }
}

// --- The window's icons -------------------------------------------------------------------------

/// WM_SETICON's and WM_GETICON's wParam: the small icon (the caption's) and the big one
/// (Alt+Tab's).
pub(crate) const ICON_SMALL: u32 = 0;
pub(crate) const ICON_BIG: u32 = 1;

/// The icons WM_SETICON gave a window: (window, big, small), 0 for none, in a table that grows
/// with the windows holding any ([`crate::records`]). DefWindowProc runs in the window's own
/// process, which answers its WM_GETICON, so the process keeps them (Windows 2000 keeps them as the
/// window's internal properties); its WM_NCDESTROY drops the record.
pub(crate) static ICONS: Table<3> = Table::new();

/// DefWindowProc's WM_GETICON: the window's big or small icon (`which`), 0 for none or for another
/// `which`.
pub(crate) fn icon_of(window: usize, which: u32) -> u32 {
    let slot = match which {
        ICON_BIG => 1,
        ICON_SMALL => 2,
        _ => return 0,
    };
    ICONS
        .with(|icons| icons.get(window))
        .map_or(0, |record| record[slot] as u32)
}

/// DefWindowProc's WM_SETICON: the window's big or small icon (`which`) set to `icon` (0: none),
/// the one it replaces answered (0 for another `which`). As guimsg `icon` shows Windows 2000's, a
/// big icon set while the window has no small one leaves ERROR_INVALID_HANDLE as the last error:
/// Windows 2000 makes the caption's small icon from the big one then, and the copy of the stock
/// icon the capture sets failed (inferred: WM_GETICON's small icon stays NULL). F2K's icons hold
/// no image to copy, so it keeps none, and leaves the same error.
pub(crate) fn set_icon(window: usize, which: u32, icon: u32) -> u32 {
    let slot = match which {
        ICON_BIG => 1,
        ICON_SMALL => 2,
        _ => return 0,
    };
    if which == ICON_BIG && icon != 0 && icon_of(window, ICON_SMALL) == 0 {
        imports::set_last_error(ERROR_INVALID_HANDLE);
    }
    let record = ICONS.with(|icons| icons.get(window));
    if record.is_none() && (icon == 0 || window == 0) {
        return 0;
    }
    let mut record = record.unwrap_or([window, 0, 0]);
    let previous = record[slot] as u32;
    record[slot] = icon as usize;
    if record[1] == 0 && record[2] == 0 {
        forget_icons(window);
    } else if !keep_record(&ICONS, record) {
        // No room for a new record: the window keeps no icon, as before the call.
        return 0;
    }
    previous
}

/// The window's icons forgotten as it goes (its handle may name another window later).
pub(crate) fn forget_icons(window: usize) {
    let _ = ICONS.with(|icons| icons.take(window));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::imports::host::procedure;
    use crate::message::tests::*;
    use crate::message::{def_window_proc_a, def_window_proc_w, default_procedure};
    use crate::window::create_window_ex_a;

    /// The UI state as menus `cues` captured it: UIS_CLEAR of a clear flag changes nothing,
    /// UIS_SET sets it, UIS_INITIALIZE clears it; a window's state is kept until it goes.
    #[test]
    fn the_ui_state_follows_the_capture() {
        let hide_accel = |action: u32| action | (2 << 16);
        assert_eq!(ui_state_after(0, hide_accel(UIS_CLEAR)), 0);
        assert_eq!(ui_state_after(0, hide_accel(UIS_SET)), 2);
        assert_eq!(ui_state_after(2, hide_accel(UIS_INITIALIZE)), 0);
        assert_eq!(ui_state_after(3, hide_accel(UIS_CLEAR)), 1);
        let window = 0xDEAD_0;
        assert_eq!(ui_state(window), 0);
        set_ui_state(window, 2);
        assert_eq!(ui_state(window), 2);
        assert_eq!(default_procedure(window, WM_QUERYUISTATE, 0, 0, false), 2);
        forget_ui_state(window);
        assert_eq!(ui_state(window), 0);
    }

    /// How many windows the process keeps a UI state and icons for.
    fn records_held() -> (usize, usize) {
        (
            UI_STATES.with(|states| states.len()),
            ICONS.with(|icons| icons.len()),
        )
    }

    /// More windows with a UI state and icons than the process's old fixed tables held (64 each):
    /// each answers its own, and DefWindowProc's WM_NCDESTROY leaves no record behind.
    #[test]
    fn ui_states_and_icons_past_a_fixed_table() {
        let held = records_held();
        let windows: std::vec::Vec<usize> = (0..100).map(|_| window()).collect();
        for (index, &window) in windows.iter().enumerate() {
            let state = 1 + index as u32 % 3;
            default_procedure(window, WM_UPDATEUISTATE, UIS_SET | state << 16, 0, false);
            default_procedure(window, WM_SETICON, ICON_SMALL, 0x1000 + index as i32, false);
            default_procedure(window, WM_SETICON, ICON_BIG, 0x2000 + index as i32, false);
        }
        assert_eq!(records_held(), (held.0 + 100, held.1 + 100));
        for (index, &window) in windows.iter().enumerate() {
            let state = 1 + index as i32 % 3;
            assert_eq!(
                default_procedure(window, WM_QUERYUISTATE, 0, 0, false),
                state
            );
            assert_eq!(
                default_procedure(window, WM_GETICON, ICON_SMALL, 0, false),
                0x1000 + index as i32
            );
            assert_eq!(
                default_procedure(window, WM_GETICON, ICON_BIG, 0, false),
                0x2000 + index as i32
            );
        }
        // Icons and a state set back to none leave no record either.
        let first = windows[0];
        default_procedure(first, WM_SETICON, ICON_SMALL, 0, false);
        default_procedure(first, WM_SETICON, ICON_BIG, 0, false);
        default_procedure(
            first,
            WM_UPDATEUISTATE,
            UIS_CLEAR | UISF_ALL << 16,
            0,
            false,
        );
        assert_eq!(records_held(), (held.0 + 99, held.1 + 99));
        for &window in &windows {
            assert_eq!(crate::window::destroy_window(window), 1);
        }
        assert_eq!(records_held(), held);
    }

    fn swallows_ncdestroy(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        if message == WM_NCDESTROY {
            return 0;
        }
        def_window_proc_a(window as usize, message, wparam, lparam)
    }

    /// A window whose procedure keeps WM_NCDESTROY from DefWindowProc leaves its record; a table
    /// out of room drops such records of windows that are gone before it grows.
    #[test]
    fn records_of_gone_windows_go_before_the_table_grows() {
        let class = WndClass {
            wnd_proc: procedure(swallows_ncdestroy) as usize,
            class_name: c"F2KSwallow".as_ptr() as usize,
            ..WndClass::default()
        };
        let make = || {
            // SAFETY: a WNDCLASSA of the test's own, and its name.
            let window = unsafe {
                create_window_ex_a(
                    0,
                    c"F2KSwallow".as_ptr().cast(),
                    core::ptr::null(),
                    0x8000_0000,
                    0,
                    0,
                    10,
                    10,
                    0,
                    0,
                    0,
                    0,
                )
            };
            assert_ne!(window, 0);
            default_procedure(window, WM_UPDATEUISTATE, UIS_SET | 2 << 16, 0, false);
            window
        };
        // SAFETY: as above.
        unsafe { register_class_a(&class) };
        let held = UI_STATES.with(|states| states.len());
        assert_eq!(held, 0, "this thread's table starts empty");
        let gone: std::vec::Vec<usize> = (0..20).map(|_| make()).collect();
        for &window in &gone {
            crate::window::destroy_window(window);
        }
        let capacity = UI_STATES.with(|states| states.capacity());
        assert_eq!(UI_STATES.with(|states| states.len()), 20);
        let live: std::vec::Vec<usize> = (20..capacity).map(|_| make()).collect();
        assert_eq!(UI_STATES.with(|states| states.len()), capacity);
        let one_more = make();
        assert_eq!(UI_STATES.with(|states| states.len()), live.len() + 1);
        assert_eq!(UI_STATES.with(|states| states.capacity()), capacity);
        assert!(gone.iter().all(|&window| ui_state(window) == 0));
        assert_eq!(ui_state(one_more), 2);
        for &window in live.iter().chain([&one_more]) {
            forget_ui_state(window);
            crate::window::destroy_window(window);
        }
        assert_eq!(UI_STATES.with(|states| states.len()), 0);
    }

    /// guimsg `icon`: DefWindowProc keeps a window's big and small icons apart, WM_SETICON
    /// answering the one it replaces and WM_GETICON the one set (NULL before any, and after a NULL
    /// set); a big icon set while the window has no small one leaves ERROR_INVALID_HANDLE, and no
    /// other call touches the last error; the window's icons go with it.
    ///
    /// Pins: user32.DefWindowProcW
    #[test]
    fn the_icons_are_kept_big_and_small() {
        let (application, hand) = (0x1_0010, 0x1_0020);
        let window = window();
        let call = |message: u32, which: u32, icon: u32| {
            arm();
            let answer = def_window_proc_w(window, message, which, icon as i32) as u32;
            let error = last_error();
            (answer, (error != UNSET).then_some(error))
        };
        assert_eq!(call(WM_GETICON, ICON_BIG, 0), (0, None));
        assert_eq!(call(WM_GETICON, ICON_SMALL, 0), (0, None));
        assert_eq!(call(WM_SETICON, ICON_BIG, application), (0, Some(6)));
        assert_eq!(call(WM_GETICON, ICON_BIG, 0), (application, None));
        assert_eq!(call(WM_GETICON, ICON_SMALL, 0), (0, None));
        assert_eq!(call(WM_SETICON, ICON_SMALL, hand), (0, None));
        assert_eq!(call(WM_GETICON, ICON_SMALL, 0), (hand, None));
        assert_eq!(call(WM_SETICON, ICON_BIG, hand), (application, None));
        assert_eq!(call(WM_GETICON, ICON_BIG, 0), (hand, None));
        assert_eq!(call(WM_SETICON, ICON_BIG, 0), (hand, None));
        assert_eq!(call(WM_GETICON, ICON_BIG, 0), (0, None));
        assert_eq!(call(WM_GETICON, ICON_SMALL, 0), (hand, None));
        assert_eq!(call(WM_GETICON, 7, 0), (0, None));
        assert_eq!(def_window_proc_w(window, WM_CLOSE, 0, 0), 0);
        assert_eq!(icon_of(window, ICON_SMALL), 0, "its icons went with it");
    }
}
