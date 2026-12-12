//! The window tree, enumeration, showing and placement: part of [`crate::window`].

use rtl::user::{WS_CHILD, WS_MAXIMIZE, WS_MINIMIZE, WS_POPUP};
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
