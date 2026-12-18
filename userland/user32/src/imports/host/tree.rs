//! The window tree's stand-ins: FindWindowEx's search over the stand-ins' window manager, and
//! SetParent and GetAncestor over its links.

use rtl::status::*;
use rtl::user::*;

use super::*;

/// NtUserFindWindowEx's stand-in: the first child of `parent` (0: the top-level windows, the
/// message window's tree searched too when theirs held no match and no after window was given;
/// HWND_MESSAGE: the message window) after `after` (0: from the top) of the class `class` (a
/// string's units or an atom; a string naming no class is refused with ERROR_FILE_NOT_FOUND
/// carried, an atom naming none simply matches nothing) titled `name` (compared without regard
/// to case), 0 for any of either: its handle, 0 for none. A parent or after handle naming no live
/// window is STATUS_INVALID_HANDLE; an after that is not the parent's child answers 0. The walk
/// follows the kernel's link order — a parent's non-WS_CHILD children, linked at the top, newest
/// first, then its WS_CHILD children, linked at the bottom, in creation order — with later
/// z-order changes unmodeled. Chosen where no capture reaches: no message-tree search once an
/// after window is given, and handle validation before the class-name refusal.
pub unsafe extern "system" fn NtUserFindWindowEx(
    parent: usize,
    after: usize,
    class: usize,
    name: usize,
    found: *mut u32,
) -> u32 {
    let class = (class != 0).then(|| name_at(class));
    let title = (name != 0).then(|| {
        // SAFETY: the caller's NUL-terminated name.
        unsafe { rtl::cstr::units_until_nul(name as *const u16) }.to_vec()
    });
    let answer = wm(|wm| {
        let (parent, top_level) = if parent == 0 {
            (DESKTOP_WINDOW, true)
        } else if parent == HWND_MESSAGE as usize {
            (MESSAGE_WINDOW, false)
        } else {
            match wm.window(parent) {
                Ok(_) => (parent as u32, false),
                Err(status) => return Err(status),
            }
        };
        if after != 0 {
            match wm.window(after) {
                Ok(w) if w.parent == parent => {}
                Ok(_) => return Ok(0),
                Err(status) => return Err(status),
            }
        }
        let atom = match &class {
            Some(name) => match wm.class(name) {
                Some(class) => Some(class.atom),
                None => match name {
                    Ok(_) => return Err(FILE_NOT_FOUND),
                    Err(atom) => Some(*atom),
                },
            },
            None => None,
        };
        let search = |wm: &Wm, parent: u32, after: usize| -> u32 {
            let mut started = after == 0;
            // The kernel's link order for a parent's children: the non-WS_CHILD windows linked
            // at the top sit at the head, newest first; the WS_CHILD children linked at the
            // bottom follow in creation order.
            let top = wm
                .windows
                .iter()
                .filter(|w| w.alive && w.parent == parent && w.style & WS_CHILD == 0)
                .rev();
            let bottom = wm
                .windows
                .iter()
                .filter(|w| w.alive && w.parent == parent && w.style & WS_CHILD != 0);
            for w in top.chain(bottom) {
                if !started {
                    started = w.handle as usize == after;
                    continue;
                }
                if atom.is_none_or(|a| a == w.atom)
                    && title
                        .as_ref()
                        .is_none_or(|t| rtl::text::eq_ignore_case(&w.text, t))
                {
                    return w.handle;
                }
            }
            0
        };
        let found = search(wm, parent, after);
        if found != 0 {
            return Ok(found);
        }
        if top_level && after == 0 {
            return Ok(search(wm, MESSAGE_WINDOW, 0));
        }
        Ok(0)
    });
    match answer {
        Ok(answer) => {
            // SAFETY: the caller's out-pointer.
            unsafe { found.write(answer) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// SetParent's stand-in: the window reparented (`new_parent` 0 the desktop, MESSAGE_WINDOW the
/// message window), its old parent's handle answered; a loop in the new parent's chain refused
/// with STATUS_INVALID_PARAMETER, an unknown handle with STATUS_INVALID_HANDLE.
pub unsafe extern "system" fn NtUserSetParent(
    window: usize,
    new_parent: usize,
    old_parent: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        if wm.window(window).is_err() {
            return Err(STATUS_INVALID_HANDLE);
        }
        let message_window = MESSAGE_WINDOW as usize;
        let new = match new_parent {
            0 => DESKTOP_WINDOW,
            handle if handle == message_window => MESSAGE_WINDOW,
            handle => {
                if wm.window(handle).is_err() {
                    return Err(STATUS_INVALID_HANDLE);
                }
                handle as u32
            }
        };
        let mut current = new;
        while current != 0 {
            if current as usize == window {
                return Err(STATUS_INVALID_PARAMETER);
            }
            current = wm
                .windows
                .iter()
                .find(|w| w.alive && w.handle == current)
                .map_or(0, |w| w.parent);
        }
        let old = wm.window(window).unwrap().parent;
        wm.window(window).unwrap().parent = new;
        Ok(old)
    });
    match answer {
        Ok(old) => {
            // SAFETY: the caller's out-pointer.
            unsafe { old_parent.write(old) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// GetAncestor's stand-in: GA_PARENT the window's real parent, GA_ROOT the top of its parent
/// chain (the walk stops at the desktop's and the message window's children), GA_ROOTOWNER the
/// end of its GetParent chain; the desktop answers 0, an unknown handle STATUS_INVALID_HANDLE, a
/// flag outside the GA_* range STATUS_INVALID_PARAMETER.
pub unsafe extern "system" fn NtUserGetAncestor(
    window: usize,
    flags: u32,
    ancestor: *mut u32,
) -> u32 {
    let answer = wm(|wm| {
        let Some(w) = wm
            .windows
            .iter()
            .find(|w| w.alive && w.handle as usize == window && window != 0)
        else {
            return Err(STATUS_INVALID_HANDLE);
        };
        if !(GA_PARENT..=GA_ROOTOWNER).contains(&flags) {
            return Err(STATUS_INVALID_PARAMETER);
        }
        if w.handle == DESKTOP_WINDOW {
            return Ok(0);
        }
        let parent_of = |wm: &Wm, handle: u32| {
            wm.windows
                .iter()
                .find(|w| w.alive && w.handle == handle)
                .map(|w| w.parent)
                .unwrap_or(0)
        };
        let answer = if flags == GA_PARENT {
            w.parent
        } else if flags == GA_ROOT {
            let mut current = w.handle;
            loop {
                let parent = parent_of(wm, current);
                if parent == 0 || parent == DESKTOP_WINDOW || parent == MESSAGE_WINDOW {
                    break current;
                }
                current = parent;
            }
        } else {
            // GA_ROOTOWNER: the stand-ins hold no owners, so the GetParent chain is the parent
            // chain of a child and ends at any other window.
            let mut current = w.handle;
            loop {
                let window = wm
                    .windows
                    .iter()
                    .find(|x| x.alive && x.handle == current)
                    .unwrap();
                let next = if window.style & WS_CHILD != 0 {
                    window.parent
                } else {
                    0
                };
                if next == 0 {
                    break current;
                }
                current = next;
            }
        };
        Ok(answer)
    });
    match answer {
        Ok(answer) => {
            // SAFETY: the caller's out-pointer.
            unsafe { ancestor.write(answer) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}
