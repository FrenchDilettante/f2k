//! The window tree, enumeration, showing and placement: part of [`crate::window`].

use rtl::user::{
    HWND_PARAM_LOCK_SHOW_OWNED_POPUPS,
    WS_CHILD,
    WS_MAXIMIZE,
    WS_MINIMIZE,
    WS_POPUP,
    WS_VISIBLE,
};
use rtl::window::*;

use super::*;
use crate::imports::{self};
use crate::records::WindowList;
use crate::{answered, failed, Out};

// --- The window tree ----------------------------------------------------------------------------

/// GetParent: a child window's parent, a pop-up window's owner, NULL for any other window (an
/// overlapped window, owned or not: the wintree capture's parent block) with the last error
/// untouched; NULL with 1400 for a handle naming no window. The style is read as it is now: a
/// pop-up whose WS_POPUP was taken off answers NULL.
#[unsafe(export_name = "f2k_export_GetParent")]
pub extern "system" fn get_parent(window: usize) -> usize {
    let Some(info) = answered(window_info(window)) else {
        return 0;
    };
    let Some(own) = answered(links(window)) else {
        return 0;
    };
    if info.style & WS_CHILD != 0 {
        own.parent as usize
    } else if info.style & WS_POPUP != 0 {
        own.owner as usize
    } else {
        0
    }
}

/// GetTopWindow: the child at the top of the window's children's z-order (the desktop's, the
/// top-level windows', for NULL); NULL when it has none (the last error untouched), or with 1400
/// for a handle naming no window.
#[unsafe(export_name = "f2k_export_GetTopWindow")]
pub extern "system" fn get_top_window(window: usize) -> usize {
    let window = if window == 0 {
        get_desktop_window()
    } else {
        window
    };
    answered(links(window)).map_or(0, |own| own.child as usize)
}

/// BringWindowToTop: the window to the top of its siblings' z-order, as Windows 2000's
/// SetWindowPos(HWND_TOP, SWP_NOMOVE | SWP_NOSIZE); FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_BringWindowToTop")]
pub extern "system" fn bring_window_to_top(window: usize) -> u32 {
    set_window_pos(window, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE)
}

/// The windows below `parent`, from the top of each z-order: its children only, or with
/// `descendants` every window under them too, each child followed by its own (depth first, as
/// Windows 2000's NtUserBuildHwndList lists them), as many as there are; none when the heap has no
/// room for the list. The list is taken before any callback runs.
///
/// The walk climbs back up through each window's parent once its subtree is done, so it keeps no
/// stack: it goes as deep as the windows nest (the window manager's limit, 100, Windows 2000's).
fn window_list(parent: usize, descendants: bool) -> Option<WindowList> {
    let mut list = WindowList::new();
    let mut current = links(parent).map_or(0, |own| own.child);
    while current != 0 {
        if !list.push(current as usize) {
            return None;
        }
        let own = links(current as usize).unwrap_or_default();
        if descendants && own.child != 0 {
            current = own.child;
            continue;
        }
        // The next window after `current`'s subtree: its next sibling, or the next sibling of the
        // nearest window above it that has one, below `parent`.
        let mut done = own;
        current = loop {
            if done.next != 0 {
                break done.next;
            }
            if !descendants || done.parent == 0 || done.parent as usize == parent {
                break 0;
            }
            done = links(done.parent as usize).unwrap_or_default();
        };
    }
    Some(list)
}

/// The enumerations' walk: `proc` called with each window below `parent` ([`window_list`]) still
/// alive and `lparam`, until it answers 0. FALSE when it stopped one early or there is none (the
/// callback never called: the wintree capture's enum block), TRUE once every window was given;
/// FALSE with ERROR_NOT_ENOUGH_MEMORY when the heap has no room for the list.
fn enumerate(parent: usize, descendants: bool, proc: usize, lparam: u32) -> u32 {
    let Some(list) = window_list(parent, descendants) else {
        return failed(crate::ERROR_NOT_ENOUGH_MEMORY).unwrap_or(0);
    };
    if list.is_empty() {
        return 0;
    }
    for &window in list.as_slice() {
        if !is_window_alive(window) {
            continue;
        }
        if imports::call_window_enum_procedure(proc as u32, window as u32, lparam) == 0 {
            return 0;
        }
    }
    1
}

/// EnumWindows: `proc` called with each top-level window, from the top of the z-order, and
/// `lparam`, until it answers FALSE; FALSE when it did (the last error untouched), TRUE once
/// every window was given.
#[unsafe(export_name = "f2k_export_EnumWindows")]
pub extern "system" fn enum_windows(proc: usize, lparam: u32) -> u32 {
    enumerate(get_desktop_window(), false, proc, lparam)
}

/// EnumChildWindows: `proc` called with each window under `parent`, its children from the top of
/// their z-order each followed by the windows under it, and `lparam`, until it answers FALSE;
/// FALSE when it did or there is none to call it with (the last error untouched), TRUE once
/// every window was given; FALSE with 1400 for a handle naming no window. A NULL parent
/// enumerates the top-level windows alone, as EnumWindows does (the wintree capture's enum
/// block: no child of them is given).
#[unsafe(export_name = "f2k_export_EnumChildWindows")]
pub extern "system" fn enum_child_windows(parent: usize, proc: usize, lparam: u32) -> u32 {
    if parent == 0 {
        return enum_windows(proc, lparam);
    }
    if answered(links(parent)).is_none() {
        return 0;
    }
    enumerate(parent, true, proc, lparam)
}

/// GetLastActivePopup: the window last active among `window` and the windows it owns (the
/// window manager notes it at each activation, and gives it back to the owner when that window
/// is destroyed); the window itself when none was; NULL with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_GetLastActivePopup")]
pub extern "system" fn get_last_active_popup(window: usize) -> usize {
    match answered(links(window)) {
        None => 0,
        Some(own) if own.last_active != 0 => own.last_active as usize,
        Some(_) => window,
    }
}

/// ShowWindow: the show command carried out, the messages it sent received; nonzero when the
/// window was visible before (the kernel's answer), 0 with the last error for a failure.
#[unsafe(export_name = "f2k_export_ShowWindow")]
pub extern "system" fn show_window(window: usize, command: i32) -> u32 {
    let answer = imports::show_window(window, command);
    answered(answer).unwrap_or(0)
}

/// ShowWindowAsync: the show command posted to the window's thread (the kernel carries it out at
/// once); TRUE, or FALSE with the last error. It waits for nothing, so it receives nothing.
#[unsafe(export_name = "f2k_export_ShowWindowAsync")]
pub extern "system" fn show_window_async(window: usize, command: i32) -> u32 {
    answered(imports::show_window_async(window, command)).is_some() as u32
}

/// IsIconic: whether the window is minimized (WS_MINIMIZE); FALSE with 1400 for a handle naming no
/// window.
#[unsafe(export_name = "f2k_export_IsIconic")]
pub extern "system" fn is_iconic(window: usize) -> u32 {
    answered(window_info(window)).is_some_and(|info| info.style & WS_MINIMIZE != 0) as u32
}

/// IsZoomed: whether the window is maximized (WS_MAXIMIZE); FALSE with 1400 for a handle naming no
/// window.
#[unsafe(export_name = "f2k_export_IsZoomed")]
pub extern "system" fn is_zoomed(window: usize) -> u32 {
    answered(window_info(window)).is_some_and(|info| info.style & WS_MAXIMIZE != 0) as u32
}

/// CloseWindow: the window minimized — a show of SW_SHOWMINIMIZED — unless it is already; TRUE,
/// or FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_CloseWindow")]
pub extern "system" fn close_window(window: usize) -> u32 {
    let Some(info) = answered(window_info(window)) else {
        return 0;
    };
    if info.style & WS_MINIMIZE == 0 {
        let _ = imports::show_window(window, SW_SHOWMINIMIZED);
    }
    1
}

/// OpenIcon: the minimized window restored — a show of SW_SHOWNORMAL — unless it is not
/// minimized; TRUE, or FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_OpenIcon")]
pub extern "system" fn open_icon(window: usize) -> u32 {
    let Some(info) = answered(window_info(window)) else {
        return 0;
    };
    if info.style & WS_MINIMIZE != 0 {
        let _ = imports::show_window(window, SW_SHOWNORMAL);
    }
    1
}

/// AnyPopup: whether any top-level window with an owner is visible; FALSE when none is.
#[unsafe(export_name = "f2k_export_AnyPopup")]
pub extern "system" fn any_popup() -> u32 {
    let desktop = get_desktop_window();
    children(desktop).any(|window| {
        links(window).map_or(false, |links| links.owner != 0)
            && window_info(window).map_or(false, |info| info.style & WS_VISIBLE != 0)
    }) as u32
}

/// ShowOwnedPopups: every pop-up the window owns hidden (`show` 0) or shown back, the messages
/// they sent received; TRUE, or FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_ShowOwnedPopups")]
pub extern "system" fn show_owned_popups(window: usize, show: u32) -> u32 {
    answered(imports::call_hwnd_param_lock(
        window,
        show,
        HWND_PARAM_LOCK_SHOW_OWNED_POPUPS,
    ))
    .is_some() as u32
}

/// GetWindowPlacement: the window's show state and places into the caller's WINDOWPLACEMENT, its
/// length set to the structure's whatever the caller's said (the guigeo capture's length of 0 is
/// answered); TRUE, or FALSE with 1400 for a handle naming no window.
///
/// # Safety
///
/// The caller's WINDOWPLACEMENT, as for the platform's.
#[unsafe(export_name = "f2k_export_GetWindowPlacement")]
pub unsafe extern "system" fn get_window_placement(
    window: usize,
    placement: *mut WindowPlacement,
) -> u32 {
    // SAFETY: the caller's structure.
    let mut placement = unsafe { Out::new(placement) };
    match answered(imports::window_placement(window)) {
        Some(answer) => {
            placement.set(answer);
            1
        }
        None => 0,
    }
}

/// SetWindowPlacement: the caller's WINDOWPLACEMENT made the window's (its normal place, its
/// minimized and maximized positions, WPF_RESTORETOMAXIMIZED) and its show command carried out, the
/// messages they sent received; TRUE, or FALSE with 87 for a length that is not the structure's,
/// 1400 for a handle naming no window.
///
/// # Safety
///
/// The caller's WINDOWPLACEMENT, as for the platform's.
#[unsafe(export_name = "f2k_export_SetWindowPlacement")]
pub unsafe extern "system" fn set_window_placement(
    window: usize,
    placement: *const WindowPlacement,
) -> u32 {
    // SAFETY: the caller's structure.
    let placement = unsafe { rtl::edge::In::new(placement) }.read();
    let answer = imports::set_window_placement(window, &placement);
    answered(answer).is_some() as u32
}

#[cfg(test)]
mod tests {
    use rtl::user::{WM_SHOWWINDOW, WS_BORDER, WS_OVERLAPPEDWINDOW, WS_POPUP};
    use rtl::window::SW_SHOWNA;
    use rtl::winerror::ERROR_INVALID_WINDOW_HANDLE;

    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::imports::host::{procedure, LAST_ERROR};

    const UNSET: u32 = 0xF2F2_F2F2;

    std::thread_local! {
        static SEEN: core::cell::RefCell<std::vec::Vec<(u32, u32, u32, i32)>> =
            const { core::cell::RefCell::new(std::vec::Vec::new()) };
    }

    fn recorder(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        SEEN.with(|seen| seen.borrow_mut().push((window, message, wparam, lparam)));
        0
    }

    /// The messages a window was sent, as (message, wparam, lparam).
    fn sent_to(window: usize) -> std::vec::Vec<(u32, u32, i32)> {
        SEEN.with(|seen| {
            seen.borrow()
                .iter()
                .filter(|&&(w, _, _, _)| w as usize == window)
                .map(|&(_, m, wp, lp)| (m, wp, lp))
                .collect()
        })
    }

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn arm() {
        LAST_ERROR.with(|error| error.set(UNSET));
        SEEN.with(|seen| seen.borrow_mut().clear());
    }

    fn register() {
        let class = WndClass {
            wnd_proc: procedure(recorder) as usize,
            instance: 0x40_0000,
            class_name: c"F2KWinTree".as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the tests' own.
        assert_ne!(unsafe { register_class_a(&class) }, 0);
    }

    /// A window of the class, through the narrow form, with the given style and parent.
    fn make(style: u32, parent: usize) -> usize {
        // SAFETY: the tests' own NUL-terminated names.
        unsafe {
            create_window_ex_a(
                0,
                c"F2KWinTree".as_ptr().cast(),
                c"t".as_ptr().cast(),
                style,
                10,
                20,
                320,
                200,
                parent,
                0,
                0x40_0000,
                0,
            )
        }
    }

    /// CloseWindow and OpenIcon, as the winmisc capture's iconic block runs them: a hidden
    /// window is minimized and thereby shown, an already minimized one is left as it is, a child
    /// is minimized all the same, and a destroyed handle fails with 1400.
    ///
    /// Pins: user32.CloseWindow, user32.OpenIcon, user32.IsIconic, user32.IsWindowVisible,
    /// user32.IsZoomed
    #[test]
    fn close_window_minimizes_and_open_icon_restores() {
        register();
        let w = make(WS_OVERLAPPEDWINDOW, 0);
        let c = make(0x4000_0000, w);
        let gone = w + 0x1000;

        arm();
        assert_eq!(is_iconic(w), 0);
        assert_eq!(is_window_visible(w), 0);
        assert_eq!(close_window(w), 1);
        assert_eq!(last_error(), UNSET);
        assert_eq!(is_iconic(w), 1);
        assert_eq!(is_window_visible(w), 1);
        assert_eq!(is_zoomed(w), 0);

        arm();
        assert_eq!(close_window(w), 1);
        assert_eq!(is_iconic(w), 1);
        assert_eq!(is_window_visible(w), 1);

        arm();
        assert_eq!(open_icon(w), 1);
        assert_eq!(is_iconic(w), 0);
        assert_eq!(is_window_visible(w), 1);

        arm();
        assert_eq!(open_icon(w), 1);
        assert_eq!(is_iconic(w), 0);

        arm();
        assert_eq!(close_window(c), 1);
        assert_eq!(is_iconic(c), 1);
        assert_eq!(is_window_visible(c), 1);

        arm();
        assert_eq!(close_window(gone), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        arm();
        assert_eq!(open_icon(gone), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    }

    /// AnyPopup and ShowOwnedPopups, as the winmisc capture's popups block runs them: a shown
    /// owned pop-up makes AnyPopup answer, hiding the owner's pop-ups sends each the reason in
    /// WM_SHOWWINDOW's lParam and leaves it hidden, showing brings back only the one the walk
    /// hid, and a destroyed owner fails with 1400.
    ///
    /// Pins: user32.AnyPopup, user32.ShowOwnedPopups, user32.IsWindowVisible
    #[test]
    fn owned_popups_are_shown_and_hidden_as_a_walk() {
        register();
        let owner = make(WS_OVERLAPPEDWINDOW, 0);
        let shown = make(WS_POPUP | WS_BORDER, owner);
        let hidden = make(WS_POPUP | WS_BORDER, owner);
        let gone = owner + 0x1000;
        arm();
        assert_eq!(show_window(shown, SW_SHOWNA), 0);
        assert_eq!(is_window_visible(shown), 1);
        assert_eq!(is_window_visible(hidden), 0);
        assert_eq!(any_popup(), 1);

        arm();
        assert_eq!(show_owned_popups(owner, 0), 1);
        assert_eq!(last_error(), UNSET);
        assert_eq!(is_window_visible(shown), 0);
        assert_eq!(is_window_visible(hidden), 0);
        assert_eq!(any_popup(), 0);
        assert_eq!(
            sent_to(shown),
            [(WM_SHOWWINDOW, 0, 1)] // the owner closing, before the hide's own message
        );

        arm();
        assert_eq!(show_owned_popups(owner, 1), 1);
        assert_eq!(is_window_visible(shown), 1);
        assert_eq!(is_window_visible(hidden), 0);
        assert_eq!(any_popup(), 1);
        assert_eq!(
            sent_to(shown),
            [(WM_SHOWWINDOW, 1, 3)] // the owner opening
        );
        assert!(sent_to(hidden).is_empty());

        arm();
        assert_eq!(show_owned_popups(owner, 1), 1);
        assert!(sent_to(shown).is_empty());

        arm();
        assert_eq!(show_owned_popups(gone, 0), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    }
}
