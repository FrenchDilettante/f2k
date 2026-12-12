//! SetParent and GetAncestor: reparenting a window over the tree, and the ancestry walks.

use rtl::user::{GA_PARENT, GA_ROOT, GA_ROOTOWNER, WM_SHOWWINDOW, WS_EX_TOPMOST, WS_POPUP};
use rtl::window::{SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNORMAL};

use super::*;

impl Windows {
    /// GetAncestor's decision for `window`: GA_PARENT's answer is the real parent (the desktop
    /// for a top-level window, the message window for a message-only one, never the owner, unlike
    /// GetParent); GA_ROOT's is the top of the parent chain (the walk stops at the desktop's or
    /// the message window's children); GA_ROOTOWNER's is the end of the GetParent chain (a
    /// child's parent, a pop-up's owner, nothing for any other window). The desktop answers none
    /// (None) for every flag. `flags` is one of rtl::user's GA_*.
    pub fn ancestor(&self, window: WindowId, flags: u32) -> Option<WindowId> {
        let (desktop, message) = self.desktop_roots(window);
        if Some(window) == desktop {
            return None;
        }
        if flags == GA_PARENT {
            self.at(window).parent
        } else if flags == GA_ROOT {
            let mut current = window;
            while let Some(parent) = self.at(current).parent {
                if Some(parent) == desktop || Some(parent) == message {
                    break;
                }
                current = parent;
            }
            Some(current)
        } else if flags == GA_ROOTOWNER {
            let mut current = window;
            while let Some(parent) = self.get_parent(current) {
                current = parent;
            }
            Some(current)
        } else {
            None
        }
    }

    /// GetParent's decision for `window`: its parent when it is a child, its owner when it is a
    /// pop-up, none for any other window.
    pub(super) fn get_parent(&self, window: WindowId) -> Option<WindowId> {
        let w = self.at(window);
        if w.is_child() {
            w.parent
        } else if w.style & WS_POPUP != 0 {
            w.owner
        } else {
            None
        }
    }

    /// SetParent's decision: `window` reparented to `new_parent`, its old parent's handle the
    /// answer. The window is hidden while it moves (and shown again if it was visible), its place
    /// in the old parent's client area carried over as the new parent's coordinates, and it is
    /// linked into the new parent's child list. ERROR_INVALID_PARAMETER for a loop (the window in
    /// the new parent's own chain) or too deep a nesting, ERROR_ACCESS_DENIED for the desktop or
    /// the message window as the window, ERROR_INVALID_WINDOW_HANDLE for a window a handler
    /// destroyed meanwhile.
    pub fn set_parent(
        s: &mut dyn Session,
        window: WindowId,
        new_parent: WindowId,
    ) -> Result<Hwnd, Failure> {
        let windows = s.windows();
        if !windows.validate_parent_depth(Some(window), Some(new_parent)) {
            return Err(Failure::InvalidParameter);
        }
        // The desktop and the message window never change parent.
        let (desktop, message) = windows.desktop_roots(window);
        if Some(window) == desktop || Some(window) == message {
            return Err(Failure::AccessDenied);
        }
        // No loop: the window may not appear in the new parent's own chain.
        let mut current = Some(new_parent);
        while let Some(w) = current {
            if w == window {
                return Err(Failure::InvalidParameter);
            }
            current = windows.at(w).parent;
        }
        let old_parent = windows
            .at(window)
            .parent
            .ok_or(Failure::InvalidWindowHandle)?;
        let was_visible = windows.at(window).is_visible();
        // Whether the window is actually on the screen (it and its ancestors visible): a child
        // of a hidden parent is hidden and shown by its visibility bit and WM_SHOWWINDOW
        // alone, without a position change.
        let shown = crate::win32k::paint::is_shown(windows, window);

        // Make the window disappear from its original parent.
        if was_visible {
            if shown {
                Windows::show_window(s, window, SW_HIDE)?;
            } else {
                s.send(
                    window,
                    &mut Message {
                        message: WM_SHOWWINDOW,
                        wparam: 0,
                        lparam: 0,
                        payload: Payload::None,
                    },
                );
                let windows = s.windows();
                if !windows.pool.is_live(window) {
                    return Err(Failure::InvalidWindowHandle);
                }
                windows.at_mut(window).style &= !rtl::user::WS_VISIBLE;
            }
        }
        let windows = s.windows();
        if !windows.pool.is_live(window) || !windows.pool.is_live(new_parent) {
            return Err(Failure::InvalidWindowHandle);
        }

        // The window's place in the old parent's client area, as the new parent's coordinates.
        let (x, y) = {
            let w = windows.at(window);
            let client = windows.at(old_parent).client_rect;
            (
                w.window_rect.left - client.left,
                w.window_rect.top - client.top,
            )
        };
        windows.unlink_window(window, old_parent);
        windows.at_mut(window).parent = Some(new_parent);
        // Link it into the new parent's child list: below the topmost pile when the new parent
        // is the desktop, at the head otherwise.
        let z = if Some(new_parent) == desktop && windows.at(window).ex_style & WS_EX_TOPMOST == 0 {
            s.foreground_insert_after(window)
        } else {
            ZOrder::Top
        };
        let windows = s.windows();
        windows.link_window(window, z, new_parent);

        // Move it to the place it held, without reordering or resizing (no activation when
        // either parent is the message window).
        let mut flags = SWP_NOZORDER | SWP_NOSIZE;
        if Some(old_parent) == message || Some(new_parent) == message {
            flags |= SWP_NOACTIVATE;
        }
        Windows::set_window_pos(s, window, InsertAfter::Top, x, y, 0, 0, flags)?;

        // Show it again if it was visible.
        if was_visible {
            if shown {
                Windows::show_window(s, window, SW_SHOWNORMAL)?;
            } else {
                s.send(
                    window,
                    &mut Message {
                        message: WM_SHOWWINDOW,
                        wparam: 1,
                        lparam: 0,
                        payload: Payload::None,
                    },
                );
                let windows = s.windows();
                if !windows.pool.is_live(window) {
                    return Err(Failure::InvalidWindowHandle);
                }
                windows.at_mut(window).style |= rtl::user::WS_VISIBLE;
            }
        }
        let windows = s.windows();
        Ok(windows.handle_of(old_parent))
    }
}

#[cfg(test)]
mod tests {
    use rtl::user::{WS_CHILD, WS_OVERLAPPED, WS_POPUP, WS_VISIBLE};

    use super::*;
    use crate::win32k::window::testkit::*;

    /// GetAncestor over the stand-ins' tree: GA_PARENT is the real parent (the desktop for a
    /// top-level window, the message window for a message-only one, never the owner), GA_ROOT
    /// the top of the parent chain, GA_ROOTOWNER the end of the owner chain; the desktop answers
    /// none for every flag.
    ///
    /// Pins: user32.GetAncestor
    #[test]
    fn the_ancestry_walks() {
        let (w, c, t, atom, desk, msg) = setup();
        let mut pump = Rec::new(t);
        let top = create(w, c, t, atom, WS_OVERLAPPED, &mut pump).unwrap();
        let mut a = args(atom, WS_CHILD);
        a.parent = Some(top);
        let child = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        let mut a = args(atom, WS_CHILD);
        a.parent = Some(child);
        let grand = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        let mut a = args(atom, WS_POPUP);
        a.parent = Some(top);
        let owned = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        let mut a = args(atom, WS_POPUP);
        a.parent = Some(owned);
        let owned2 = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        let mut a = args(atom, 0);
        a.parent = Some(msg);
        let only = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();

        assert_eq!(w.ancestor(top, GA_PARENT), Some(desk));
        assert_eq!(w.ancestor(top, GA_ROOT), Some(top));
        assert_eq!(w.ancestor(top, GA_ROOTOWNER), Some(top));
        assert_eq!(w.ancestor(child, GA_PARENT), Some(top));
        assert_eq!(w.ancestor(child, GA_ROOT), Some(top));
        assert_eq!(w.ancestor(child, GA_ROOTOWNER), Some(top));
        assert_eq!(w.ancestor(grand, GA_PARENT), Some(child));
        assert_eq!(w.ancestor(grand, GA_ROOT), Some(top));
        assert_eq!(w.ancestor(grand, GA_ROOTOWNER), Some(top));
        // An owned pop-up's real parent is the desktop; its root owner is its owner's chain's end.
        assert_eq!(w.ancestor(owned, GA_PARENT), Some(desk));
        assert_eq!(w.ancestor(owned, GA_ROOT), Some(owned));
        assert_eq!(w.ancestor(owned, GA_ROOTOWNER), Some(top));
        assert_eq!(w.ancestor(owned2, GA_PARENT), Some(desk));
        assert_eq!(w.ancestor(owned2, GA_ROOT), Some(owned2));
        assert_eq!(w.ancestor(owned2, GA_ROOTOWNER), Some(top));
        // A message-only window's parent is the message window; its root is itself.
        assert_eq!(w.ancestor(only, GA_PARENT), Some(msg));
        assert_eq!(w.ancestor(only, GA_ROOT), Some(only));
        assert_eq!(w.ancestor(only, GA_ROOTOWNER), Some(only));
        // The desktop answers none.
        assert_eq!(w.ancestor(desk, GA_PARENT), None);
        assert_eq!(w.ancestor(desk, GA_ROOT), None);
        assert_eq!(w.ancestor(desk, GA_ROOTOWNER), None);
    }

    /// SetParent: a child moved under another parent keeps its place in the new parent's client
    /// area and answers the old parent; the messages the move sends are the position ones; a
    /// loop (the window in the new parent's chain, or itself) is refused with
    /// ERROR_INVALID_PARAMETER; the desktop and the message window never move.
    ///
    /// Pins: user32.SetParent
    #[test]
    fn reparenting() {
        let (w, c, t, atom, desk, msg) = setup();
        let mut pump = Rec::new(t);
        let p1 = create(w, c, t, atom, WS_OVERLAPPED, &mut pump).unwrap();
        let mut a = args(atom, WS_OVERLAPPED);
        a.x = 100;
        a.y = 100;
        let p2 = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        let mut a = args(atom, WS_CHILD);
        a.parent = Some(p1);
        a.x = 5;
        a.y = 6;
        let child = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();

        // Refusals: a loop (the window in the new parent's chain), the window itself, the
        // desktop and the message window as the window.
        assert_eq!(
            Windows::set_parent(&mut pump.on(w, c), p1, child),
            Err(Failure::InvalidParameter)
        );
        assert_eq!(
            Windows::set_parent(&mut pump.on(w, c), child, child),
            Err(Failure::InvalidParameter)
        );
        assert_eq!(
            Windows::set_parent(&mut pump.on(w, c), desk, p1),
            Err(Failure::AccessDenied)
        );
        assert_eq!(
            Windows::set_parent(&mut pump.on(w, c), msg, p1),
            Err(Failure::AccessDenied)
        );

        // The move: the old parent answered, the links relinked, the place carried over.
        pump.events.clear();
        let old = Windows::set_parent(&mut pump.on(w, c), child, p2).unwrap();
        assert_eq!(old, w.handle_of(p1));
        assert_eq!(w.at(child).parent, Some(p2));
        assert_eq!(w.at(p2).child, Some(child));
        assert_eq!(w.at(p1).child, None);
        assert_eq!(w.at(child).window_rect.left, w.at(p2).client_rect.left + 5);
        assert_eq!(w.at(child).window_rect.top, w.at(p2).client_rect.top + 6);
        // The position messages of the move (the child asked to activate is told so).
        use rtl::user::{WM_CHILDACTIVATE, WM_WINDOWPOSCHANGED, WM_WINDOWPOSCHANGING};
        let sent = pump.sends();
        assert_eq!(
            sent.iter()
                .filter(|(_, m)| *m == WM_WINDOWPOSCHANGING)
                .count(),
            1
        );
        assert!(sent.contains(&(child, WM_CHILDACTIVATE)));
        assert_eq!(
            sent.iter()
                .filter(|(_, m)| *m == WM_WINDOWPOSCHANGED)
                .count(),
            1
        );

        // Back under the first parent, then to the desktop with a NULL parent: WS_CHILD stays.
        let old = Windows::set_parent(&mut pump.on(w, c), child, p1).unwrap();
        assert_eq!(old, w.handle_of(p2));
        let old = Windows::set_parent(&mut pump.on(w, c), child, desk).unwrap();
        assert_eq!(old, w.handle_of(p1));
        assert_eq!(w.at(child).parent, Some(desk));
        assert!(w.at(child).is_child(), "WS_CHILD is kept");

        // A pop-up reparented keeps WS_POPUP and its real parent changes.
        let a = args(atom, WS_POPUP);
        let q = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        let old = Windows::set_parent(&mut pump.on(w, c), q, p1).unwrap();
        assert_eq!(old, w.handle_of(desk));
        assert_eq!(w.at(q).parent, Some(p1));
        assert_eq!(
            w.get_parent(q),
            None,
            "a pop-up's GetParent is its owner, none here"
        );
        let old = Windows::set_parent(&mut pump.on(w, c), q, desk).unwrap();
        assert_eq!(old, w.handle_of(p1));
    }

    /// SetParent of a visible child of a hidden parent: only WM_SHOWWINDOW around the move (no
    /// position change for the hide and the show), as the capture has it.
    ///
    /// Pins: user32.SetParent
    #[test]
    fn a_hidden_parents_child_moves_quietly() {
        let (w, c, t, atom, _desk, _msg) = setup();
        let mut pump = Rec::new(t);
        let p1 = create(w, c, t, atom, WS_OVERLAPPED, &mut pump).unwrap();
        let mut a = args(atom, WS_OVERLAPPED);
        a.x = 100;
        a.y = 100;
        let p2 = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        let mut a = args(atom, WS_CHILD | WS_VISIBLE);
        a.parent = Some(p1);
        let child = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        assert!(w.at(child).is_visible());
        assert!(
            !crate::win32k::paint::is_shown(w, child),
            "the parent is hidden"
        );

        pump.events.clear();
        let old = Windows::set_parent(&mut pump.on(w, c), child, p2).unwrap();
        assert_eq!(old, w.handle_of(p1));
        use rtl::user::{
            WM_CHILDACTIVATE,
            WM_SHOWWINDOW,
            WM_WINDOWPOSCHANGED,
            WM_WINDOWPOSCHANGING,
        };
        let messages = pump.messages();
        assert_eq!(
            messages,
            vec![
                WM_SHOWWINDOW,
                WM_WINDOWPOSCHANGING,
                WM_CHILDACTIVATE,
                WM_WINDOWPOSCHANGED,
                WM_SHOWWINDOW,
            ]
        );
        assert!(w.at(child).is_visible());
    }
}
