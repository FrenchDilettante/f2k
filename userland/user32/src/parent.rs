//! SetParent and GetAncestor: reparenting a window over the win32k window tree, and the
//! ancestry walks (GA_PARENT the real parent, GA_ROOT the top of the parent chain, GA_ROOTOWNER
//! the end of the owner chain), each over its win32k service ([`imports`]).

use crate::{answered, imports};

/// SetParent: `window` reparented to `hWndNewParent` (NULL the desktop window, HWND_MESSAGE the
/// message window); the old parent's handle, NULL with the last error for a refusal (1400 for a
/// handle naming no window, 87 for a parentage loop).
#[unsafe(export_name = "f2k_export_SetParent")]
pub extern "system" fn set_parent(window: usize, new_parent: usize) -> usize {
    answered(imports::set_parent(window, new_parent)).unwrap_or(0) as usize
}

/// GetAncestor: one of `window`'s ancestors per `gaFlags` (rtl::user's GA_*); NULL with 1400
/// for a handle naming no window, with 87 for another flag.
#[unsafe(export_name = "f2k_export_GetAncestor")]
pub extern "system" fn get_ancestor(window: usize, ga_flags: u32) -> usize {
    answered(imports::get_ancestor(window, ga_flags)).unwrap_or(0) as usize
}

#[cfg(test)]
mod tests {
    use rtl::user::{GA_PARENT, GA_ROOT, GA_ROOTOWNER, WS_CHILD, WS_OVERLAPPED};

    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::imports::host::{procedure, DESKTOP_WINDOW, LAST_ERROR};

    const UNSET: u32 = 0xF2F2_F2F2;

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn arm() {
        LAST_ERROR.with(|error| error.set(UNSET));
    }

    /// A class "F2KParentWin" of a no-op procedure.
    fn register() {
        fn recorder(_: u32, _: u32, _: u32, _: i32) -> i32 {
            0
        }
        let class = WndClass {
            wnd_proc: procedure(recorder) as usize,
            instance: 0x40_0000,
            class_name: c"F2KParentWin".as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the tests' own.
        assert_ne!(unsafe { register_class_a(&class) }, 0);
    }

    /// A window of the class with `style`, child of `parent`, at (`x`, `y`).
    fn make_at(style: u32, parent: usize, x: i32, y: i32, cx: i32, cy: i32) -> usize {
        let class: std::vec::Vec<u16> = "F2KParentWin\0".encode_utf16().collect();
        let null = core::ptr::null();
        create_window_ex_w(
            0,
            class.as_ptr(),
            null,
            style,
            x,
            y,
            cx,
            cy,
            parent,
            0,
            0,
            0,
        )
    }

    use crate::window::{create_window_ex_w, destroy_window};

    /// GetAncestor over the stand-ins' tree, and SetParent's reparenting with its old parent
    /// answered and its refusals: a loop and a destroyed window either way.
    ///
    /// Pins: user32.GetAncestor, user32.SetParent
    #[test]
    fn the_ancestry_and_the_reparenting() {
        register();
        let top = make_at(WS_OVERLAPPED, 0, 40, 40, 300, 200);
        let other = make_at(WS_OVERLAPPED, 0, 80, 80, 300, 200);
        let child = make_at(WS_CHILD, top, 10, 20, 60, 40);
        let grand = make_at(WS_CHILD, child, 5, 5, 30, 20);
        let dead = make_at(WS_OVERLAPPED, 0, 0, 0, 10, 10);
        destroy_window(dead);

        // GetAncestor: the real parent, the root, the root's owner (the stand-ins hold none, so
        // the root itself for a top-level window's child), the desktop's none.
        arm();
        assert_eq!(get_ancestor(top, GA_PARENT), DESKTOP_WINDOW as usize);
        assert_eq!(get_ancestor(top, GA_ROOT), top);
        assert_eq!(get_ancestor(top, GA_ROOTOWNER), top);
        assert_eq!(get_ancestor(child, GA_PARENT), top);
        assert_eq!(get_ancestor(grand, GA_PARENT), child);
        assert_eq!(get_ancestor(grand, GA_ROOT), top);
        assert_eq!(get_ancestor(grand, GA_ROOTOWNER), top);
        assert_eq!(get_ancestor(DESKTOP_WINDOW as usize, GA_PARENT), 0);
        assert_eq!(last_error(), UNSET);
        arm();
        assert_eq!(get_ancestor(grand, 0), 0);
        assert_eq!(last_error(), 87);
        arm();
        assert_eq!(get_ancestor(grand, 4), 0);
        assert_eq!(last_error(), 87);
        arm();
        assert_eq!(get_ancestor(dead, GA_PARENT), 0);
        assert_eq!(last_error(), 1400);
        arm();
        assert_eq!(get_ancestor(0, GA_PARENT), 0);
        assert_eq!(last_error(), 1400);

        // SetParent: the old parent answered, the links relinked.
        arm();
        assert_eq!(set_parent(child, other), top);
        assert_eq!(last_error(), UNSET);
        assert_eq!(get_ancestor(child, GA_PARENT), other);
        arm();
        assert_eq!(set_parent(child, 0), other, "NULL reparents to the desktop");
        assert_eq!(get_ancestor(child, GA_PARENT), DESKTOP_WINDOW as usize);
        arm();
        assert_eq!(set_parent(child, top), DESKTOP_WINDOW as usize);
        assert_eq!(get_ancestor(child, GA_PARENT), top);

        // Refusals: a loop, the window itself, a destroyed window either way.
        arm();
        assert_eq!(set_parent(top, child), 0);
        assert_eq!(last_error(), 87);
        arm();
        assert_eq!(set_parent(child, child), 0);
        assert_eq!(last_error(), 87);
        arm();
        assert_eq!(set_parent(dead, top), 0);
        assert_eq!(last_error(), 1400);
        arm();
        assert_eq!(set_parent(child, dead), 0);
        assert_eq!(last_error(), 1400);
        assert_eq!(get_ancestor(child, GA_PARENT), top, "unchanged");
    }
}
