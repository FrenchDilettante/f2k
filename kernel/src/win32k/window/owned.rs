//! The walks over a window's owned pop-ups: ShowOwnedPopups' show and hide, and an owned
//! pop-up's following of its owner's band change.

use rtl::user::{SW_PARENTCLOSING, SW_PARENTOPENING, WM_SHOWWINDOW, WS_EX_TOPMOST};
use rtl::window::{SW_HIDE, SW_SHOWNOACTIVATE};

use super::*;

impl Windows {
    /// Whether `window`'s chain of owners reaches `owner` (the chain is validated against loops at
    /// creation; the climb is capped all the same).
    fn owned_by(&self, window: WindowId, owner: WindowId) -> bool {
        let mut next = self.at(window).owner;
        for _ in 0..100 {
            match next {
                Some(o) if o == owner => return true,
                Some(o) => next = self.at(o).owner,
                None => return false,
            }
        }
        false
    }

    /// An owned pop-up's following of its owner's band change (the reorder in [`super::tree`],
    /// which calls this when the move sets or clears the owner's topmost bit): the owner's whole
    /// transitive owned group is re-homed as a unit at the owner's new place — one contiguous
    /// block directly above the owner, each pop-up directly above its own owner and sibling
    /// pop-ups in their current relative order — and the bit change reaches every pop-up the
    /// owner chain reaches in the same list, as the bit does at a create.
    pub(super) fn follow_owned_move(&mut self, owner: WindowId, topmost: bool) {
        let Some(parent) = self.at(owner).parent else {
            return;
        };
        self.rehome_owned(owner, parent, 100);
        self.set_owned_topmost(owner, parent, topmost);
    }

    /// A HWND_NOTOPMOST that leaves a non-topmost owner in place: no z-order move, but the
    /// owner's tree still loses the topmost bit.
    pub(super) fn clear_owned_topmost(&mut self, owner: WindowId) {
        let Some(parent) = self.at(owner).parent else {
            return;
        };
        self.set_owned_topmost(owner, parent, false);
    }

    /// The bit-change half of the owned group's following: every window in `parent`'s list whose
    /// owner chain reaches `owner` takes the owner's new topmost bit, whether it moved or not.
    fn set_owned_topmost(&mut self, owner: WindowId, parent: WindowId, topmost: bool) {
        let mut current = self.at(parent).child;
        while let Some(w) = current {
            current = self.at(w).next;
            if w != owner && self.owned_by(w, owner) {
                let record = self.at_mut(w);
                if topmost {
                    record.ex_style |= WS_EX_TOPMOST;
                } else {
                    record.ex_style &= !WS_EX_TOPMOST;
                }
            }
        }
    }

    /// Re-home `owner`'s transitive owned group as one contiguous block directly above `owner`:
    /// each direct pop-up is moved there bottom-to-top — pop-ups never move until re-homed, so
    /// this is their current relative order — directly above the top of the block gathered so
    /// far, and its own group is re-homed above it in turn. Returns the top of the block above
    /// `owner` (`owner` itself when it owns nothing).
    fn rehome_owned(&mut self, owner: WindowId, parent: WindowId, depth: u32) -> WindowId {
        if depth == 0 {
            return owner;
        }
        let mut insert = owner;
        while let Some(w) = self.next_rehome_candidate(owner, parent, insert) {
            self.unlink_window(w, parent);
            self.link_directly_above(w, insert, parent);
            insert = self.rehome_owned(w, parent, depth - 1);
        }
        insert
    }

    /// The next direct pop-up of `owner` to re-home: the bottom-most one below `owner`, else the
    /// bottom-most one above `insert` (the top of the block already gathered directly above
    /// `owner`). Pop-ups in that block sit at or below `insert` and are never candidates again,
    /// so each is moved exactly once and the walk terminates.
    fn next_rehome_candidate(
        &self,
        owner: WindowId,
        parent: WindowId,
        insert: WindowId,
    ) -> Option<WindowId> {
        let mut below = None;
        let mut seen_owner = false;
        let mut current = self.at(parent).child;
        while let Some(w) = current {
            if w == owner {
                seen_owner = true;
            } else if seen_owner && self.at(w).owner == Some(owner) {
                below = Some(w);
            }
            current = self.at(w).next;
        }
        if below.is_some() {
            return below;
        }
        let mut above = None;
        let mut found_insert = false;
        let mut current = self.at(parent).child;
        while let Some(w) = current {
            if w == insert {
                found_insert = true;
                break;
            }
            if self.at(w).owner == Some(owner) {
                above = Some(w);
            }
            current = self.at(w).next;
        }
        if found_insert {
            above
        } else {
            None
        }
    }

    /// Link `window`, already unlinked, directly above `above` in `parent`'s child list.
    fn link_directly_above(&mut self, window: WindowId, above: WindowId, parent: WindowId) {
        let mut previous = None;
        let mut current = self.at(parent).child;
        while let Some(w) = current {
            if w == above {
                break;
            }
            previous = Some(w);
            current = self.at(w).next;
        }
        match previous {
            Some(p) => self.at_mut(p).next = Some(window),
            None => self.at_mut(parent).child = Some(window),
        }
        self.at_mut(window).next = Some(above);
    }

    /// ShowOwnedPopups' decision for `owner`: every top-level window `owner` owns hidden
    /// (`show` false) or shown back, each sent WM_SHOWWINDOW with the reason in its lParam before
    /// the show or hide itself carries it out. A visible one is hidden; a hidden one is shown
    /// back only when this walk hid it (its hidden-popup flag), not when the application did. A
    /// child owner has no owned pop-ups. The owner's desktop's windows alone are walked.
    pub fn show_owned_popups(
        s: &mut dyn Session,
        owner: WindowId,
        show: bool,
    ) -> Result<(), Failure> {
        if s.windows().at(owner).is_child() {
            return Ok(());
        }
        let reason = if show {
            SW_PARENTOPENING
        } else {
            SW_PARENTCLOSING
        };
        let desktop = s.windows().at(owner).desktop;
        let high = s.windows().pool.high_water();
        for index in 0..high {
            let Some(window) = s.windows().pool.id_at(index) else {
                continue;
            };
            let windows = s.windows();
            if !windows.pool.is_live(window) {
                continue;
            }
            let (child, window_desktop, owned, visible, hidden_popup) = {
                let w = windows.at(window);
                (
                    w.is_child(),
                    w.desktop,
                    windows.owned_by(window, owner),
                    w.is_visible(),
                    w.flags.hidden_popup,
                )
            };
            if child || window_desktop != desktop || !owned {
                continue;
            }
            if !((!show && visible) || (show && !visible && hidden_popup)) {
                continue;
            }
            s.send(
                window,
                &mut Message {
                    message: WM_SHOWWINDOW,
                    wparam: show as WParam,
                    lparam: reason as LParam,
                    payload: Payload::None,
                },
            );
            let windows = s.windows();
            if !windows.pool.is_live(window) {
                continue;
            }
            windows.at_mut(window).flags.hidden_popup = !show;
            let command = if show { SW_SHOWNOACTIVATE } else { SW_HIDE };
            // The walk's show invalidates the pop-up like any other but paints no frame at once
            // (its WM_NCPAINT comes with the painting), as the winmisc capture's popups block
            // shows.
            Windows::show_window_with(s, window, command, SWP_SHOWWINDOW_OWNED)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use rtl::user::{
        WM_WINDOWPOSCHANGED,
        WM_WINDOWPOSCHANGING,
        WS_EX_TOPMOST,
        WS_OVERLAPPEDWINDOW,
        WS_POPUP,
    };
    use rtl::window::{SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOWNA};

    use super::*;
    use crate::sched::thread::ThreadId;
    use crate::win32k::class;
    use crate::win32k::window::testkit::*;

    /// An owner with two owned pop-ups, one shown: the owner, the shown and the hidden pop-up.
    fn owner_with_popups() -> (
        &'static mut Windows,
        &'static mut class::Registry,
        ThreadId,
        class::Atom,
        WindowId,
        WindowId,
        WindowId,
        Rec,
    ) {
        let (w, c, t, atom, _, _) = setup();
        let mut pump = Rec::new(t);
        let owner = create(w, c, t, atom, WS_OVERLAPPEDWINDOW, &mut pump).unwrap();
        let mut a = args(atom, WS_POPUP);
        a.parent = Some(owner);
        let shown = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        let hidden = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        pump.events.clear();
        Windows::show_window(&mut pump.on(w, c), shown, SW_SHOWNA).unwrap();
        pump.events.clear();
        (w, c, t, atom, owner, shown, hidden, pump)
    }

    /// ShowOwnedPopups' walk, as the winmisc capture's popups block runs it: a visible owned pop-up
    /// is sent WM_SHOWWINDOW with the reason (the owner closing) before its hide's own
    /// WM_SHOWWINDOW and position change, and ends hidden and marked; a hidden one is left alone;
    /// showing brings back only the one the walk hid, with the owner-opening reason, and a second
    /// show of an already visible one sends nothing.
    #[test]
    fn the_walk_hides_and_shows_back_only_its_own() {
        let (w, c, _t, _atom, owner, shown, hidden, mut pump) = owner_with_popups();
        Windows::show_owned_popups(&mut pump.on(w, c), owner, false).unwrap();
        assert!(pump.events.contains(&Ev::Send(
            shown,
            WM_SHOWWINDOW,
            0,
            SW_PARENTCLOSING as LParam
        )));
        assert!(pump.events.contains(&Ev::Send(shown, WM_SHOWWINDOW, 0, 0)));
        assert_eq!(
            pump.sends()
                .iter()
                .filter(|&&(t, m)| t == shown && m == WM_SHOWWINDOW)
                .count(),
            2
        );
        assert!(!w.at(shown).is_visible());
        assert!(w.at(shown).flags.hidden_popup);
        assert!(!w.at(hidden).is_visible());
        assert!(!w.at(hidden).flags.hidden_popup);
        assert!(!pump
            .sends()
            .iter()
            .any(|&(t, m)| t == hidden && m == WM_SHOWWINDOW));
        let shown_messages = pump
            .sends()
            .iter()
            .filter(|&&(t, _)| t == shown)
            .map(|&(_, m)| m)
            .collect::<Vec<_>>();
        assert_eq!(
            shown_messages,
            vec![
                WM_SHOWWINDOW,
                WM_SHOWWINDOW,
                WM_WINDOWPOSCHANGING,
                WM_WINDOWPOSCHANGED
            ]
        );

        pump.events.clear();
        Windows::show_owned_popups(&mut pump.on(w, c), owner, true).unwrap();
        assert!(pump.events.contains(&Ev::Send(
            shown,
            WM_SHOWWINDOW,
            1,
            SW_PARENTOPENING as LParam
        )));
        // No frame paints at once on the walk's show: its WM_NCPAINT comes with the painting.
        let shown_messages = pump
            .sends()
            .iter()
            .filter(|&&(t, _)| t == shown)
            .map(|&(_, m)| m)
            .collect::<Vec<_>>();
        assert_eq!(
            shown_messages,
            vec![
                WM_SHOWWINDOW,
                WM_SHOWWINDOW,
                WM_WINDOWPOSCHANGING,
                WM_WINDOWPOSCHANGED
            ]
        );
        assert!(w.at(shown).is_visible());
        assert!(!w.at(shown).flags.hidden_popup);
        assert!(!w.at(hidden).is_visible());
        assert!(!pump
            .sends()
            .iter()
            .any(|&(t, m)| t == hidden && m == WM_SHOWWINDOW));

        pump.events.clear();
        Windows::show_owned_popups(&mut pump.on(w, c), owner, true).unwrap();
        assert!(pump.events.is_empty());
    }

    /// The desktop's top-level windows, top to bottom.
    fn order(w: &Windows, desk: WindowId) -> Vec<WindowId> {
        let mut list = Vec::new();
        let mut current = w.at(desk).child;
        while let Some(x) = current {
            list.push(x);
            current = w.at(x).next;
        }
        list
    }

    /// Whether the desktop's list keeps every topmost window above every ordinary one: once an
    /// ordinary window is seen walking down from the top, no topmost window may follow it.
    fn topmost_prefix_holds(w: &Windows, desk: WindowId) -> bool {
        let mut seen_ordinary = false;
        let mut current = w.at(desk).child;
        while let Some(x) = current {
            let topmost = w.at(x).ex_style & WS_EX_TOPMOST != 0;
            if seen_ordinary && topmost {
                return false;
            }
            seen_ordinary |= !topmost;
            current = w.at(x).next;
        }
        true
    }

    /// A popup owned by `owner`: the create's parent names the owner.
    fn owned_popup(
        w: &mut Windows,
        c: &mut class::Registry,
        t: ThreadId,
        atom: class::Atom,
        owner: WindowId,
        pump: &mut Rec,
    ) -> WindowId {
        let mut a = args(atom, WS_POPUP);
        a.parent = Some(owner);
        Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap()
    }

    /// SetWindowPos's z-order alone, as the topmost capture's transitions ask it.
    fn z_order(
        w: &mut Windows,
        c: &mut class::Registry,
        id: WindowId,
        after: InsertAfter,
        pump: &mut Rec,
    ) {
        Windows::set_window_pos(
            &mut pump.on(w, c),
            id,
            after,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .unwrap()
    }

    /// The topmost capture's owned block as host relations over the desktop's list: an owned
    /// popup D stays above its owner A through both of A's topmost transitions (GW_OWNER
    /// already answers A), and the topmost bit reaches the owned popup with its owner.
    #[test]
    fn an_owned_popup_follows_its_owner_through_the_topmost_transitions() {
        let (w, c, t, atom, desk, _) = setup();
        let mut pump = Rec::new(t);
        let a = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        let d = owned_popup(w, c, t, atom, a, &mut pump);
        assert_eq!(w.at(d).owner, Some(a));
        assert_eq!(order(w, desk), vec![d, a], "D created above A");

        z_order(w, c, a, InsertAfter::TopMost, &mut pump);
        assert_eq!(
            order(w, desk),
            vec![d, a],
            "D follows A into the topmost band"
        );
        assert_ne!(w.at(a).ex_style & WS_EX_TOPMOST, 0);
        assert_ne!(
            w.at(d).ex_style & WS_EX_TOPMOST,
            0,
            "the bit reaches the owned popup"
        );

        z_order(w, c, a, InsertAfter::NoTopMost, &mut pump);
        assert_eq!(
            order(w, desk),
            vec![d, a],
            "D stays above A on the way back"
        );
        assert_eq!(w.at(a).ex_style & WS_EX_TOPMOST, 0);
        assert_eq!(
            w.at(d).ex_style & WS_EX_TOPMOST,
            0,
            "the bit leaves the owned popup too"
        );
    }

    /// Several owned popups keep their relative order when the owner moves: the ones the
    /// owner's move leaves below it go back directly above it, taken top to bottom, and an
    /// unrelated window keeps its place below the group.
    #[test]
    fn owned_popups_keep_their_relative_order_when_the_owner_moves() {
        let (w, c, t, atom, desk, _) = setup();
        let mut pump = Rec::new(t);
        let a = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        let d1 = owned_popup(w, c, t, atom, a, &mut pump);
        let x = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        let d2 = owned_popup(w, c, t, atom, a, &mut pump);
        assert_eq!(order(w, desk), vec![d2, x, d1, a]);

        z_order(w, c, a, InsertAfter::TopMost, &mut pump);
        assert_eq!(order(w, desk), vec![d2, d1, a, x]);
        for id in [a, d1, d2] {
            assert_ne!(w.at(id).ex_style & WS_EX_TOPMOST, 0);
        }
        assert_eq!(w.at(x).ex_style & WS_EX_TOPMOST, 0);
    }

    /// The owner's topmost change reaches the owned popups that stay above it: a popup created
    /// while the owner is topmost inherits the bit at creation, and the owner's way back out of
    /// the band takes the bit from every owned popup, moved or not.
    #[test]
    fn the_topmost_change_reaches_owned_popups_that_stay_above_the_owner() {
        let (w, c, t, atom, desk, _) = setup();
        let mut pump = Rec::new(t);
        let a = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        let d = owned_popup(w, c, t, atom, a, &mut pump);
        z_order(w, c, a, InsertAfter::TopMost, &mut pump);
        let e = owned_popup(w, c, t, atom, a, &mut pump);
        assert_ne!(
            w.at(e).ex_style & WS_EX_TOPMOST,
            0,
            "a topmost owner makes the window topmost at creation"
        );
        assert_eq!(order(w, desk), vec![e, d, a]);

        z_order(w, c, a, InsertAfter::NoTopMost, &mut pump);
        assert_eq!(order(w, desk), vec![e, d, a]);
        for id in [a, d, e] {
            assert_eq!(
                w.at(id).ex_style & WS_EX_TOPMOST,
                0,
                "the bit leaves the whole owned tree"
            );
        }
    }

    /// An owned popup of an owned popup follows the whole chain: when the owner moves, each
    /// popup goes directly above its own owner, so the tree stays stacked above the root.
    #[test]
    fn an_owned_popup_of_an_owned_popup_follows_the_whole_chain() {
        let (w, c, t, atom, desk, _) = setup();
        let mut pump = Rec::new(t);
        let a = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        let d = owned_popup(w, c, t, atom, a, &mut pump);
        let e = owned_popup(w, c, t, atom, d, &mut pump);
        assert_eq!(order(w, desk), vec![e, d, a]);

        z_order(w, c, a, InsertAfter::TopMost, &mut pump);
        assert_eq!(order(w, desk), vec![e, d, a]);
        for id in [a, d, e] {
            assert_ne!(w.at(id).ex_style & WS_EX_TOPMOST, 0);
        }

        z_order(w, c, a, InsertAfter::NoTopMost, &mut pump);
        assert_eq!(order(w, desk), vec![e, d, a]);
        for id in [a, d, e] {
            assert_eq!(w.at(id).ex_style & WS_EX_TOPMOST, 0);
        }
    }

    /// A downward band change must not strand the owner's transitive owned group above the new
    /// band boundary with its topmost bit cleared: with an unrelated topmost window below the
    /// group and an ordinary window interleaved between the pop-ups, the owner's HWND_NOTOPMOST
    /// lowers the whole group to directly above the owner, below the still-topmost window, so the
    /// topmost-prefix invariant holds and no later ordinary HWND_TOP can jump above it.
    #[test]
    fn a_downward_band_change_lowers_the_whole_owned_group() {
        let (w, c, t, atom, desk, _) = setup();
        let mut pump = Rec::new(t);
        // Owner A, its pop-up D, an unrelated window X interleaved, and D's own pop-up E.
        let a = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        let d = owned_popup(w, c, t, atom, a, &mut pump);
        let x = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        let e = owned_popup(w, c, t, atom, d, &mut pump);
        assert_eq!(order(w, desk), vec![e, x, d, a]);
        // An unrelated window T made topmost after all the plain creations.
        let t_ = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        z_order(w, c, t_, InsertAfter::TopMost, &mut pump);
        assert_eq!(order(w, desk), vec![t_, e, x, d, a]);
        assert!(topmost_prefix_holds(w, desk));

        // The owner into the topmost band: its whole group follows, above it.
        z_order(w, c, a, InsertAfter::TopMost, &mut pump);
        assert_eq!(order(w, desk), vec![e, d, a, t_, x]);
        for id in [a, d, e, t_] {
            assert_ne!(w.at(id).ex_style & WS_EX_TOPMOST, 0);
        }
        assert_eq!(w.at(x).ex_style & WS_EX_TOPMOST, 0);
        assert!(topmost_prefix_holds(w, desk));

        // The owner back out: the group is lowered below the still-topmost T, directly above
        // the owner, and the bit leaves the whole group. (Before the group was re-homed as a
        // unit, E and D were stranded above T with their bits cleared.)
        z_order(w, c, a, InsertAfter::NoTopMost, &mut pump);
        assert_eq!(order(w, desk), vec![t_, e, d, a, x]);
        assert_ne!(w.at(t_).ex_style & WS_EX_TOPMOST, 0, "T keeps its band");
        for id in [a, d, e, x] {
            assert_eq!(w.at(id).ex_style & WS_EX_TOPMOST, 0);
        }
        assert!(topmost_prefix_holds(w, desk));
    }

    /// A HWND_NOTOPMOST on a non-topmost owner moves nothing in the z-order, but the owner's
    /// tree still loses the topmost bit.
    #[test]
    fn notopmost_on_a_plain_owner_still_clears_its_tree() {
        let (w, c, t, atom, desk, _) = setup();
        let mut pump = Rec::new(t);
        let a = create(w, c, t, atom, WS_POPUP, &mut pump).unwrap();
        let d = owned_popup(w, c, t, atom, a, &mut pump);
        // The pop-up made topmost directly: the owner stays ordinary (the bit propagates down
        // from a band change, not up to the owner).
        z_order(w, c, d, InsertAfter::TopMost, &mut pump);
        assert_eq!(order(w, desk), vec![d, a]);
        assert_ne!(w.at(d).ex_style & WS_EX_TOPMOST, 0);
        assert_eq!(w.at(a).ex_style & WS_EX_TOPMOST, 0);

        z_order(w, c, a, InsertAfter::NoTopMost, &mut pump);
        assert_eq!(order(w, desk), vec![d, a], "no z-order move");
        assert_eq!(w.at(a).ex_style & WS_EX_TOPMOST, 0);
        assert_eq!(
            w.at(d).ex_style & WS_EX_TOPMOST,
            0,
            "the owner's tree loses the bit"
        );
    }

    /// A pop-up another window owns is not this owner's to show or hide, and a child owner's walk
    /// does nothing.
    #[test]
    fn only_the_owner_s_own_popups_are_walked() {
        let (w, c, t, atom, owner, shown, _hidden, mut pump) = owner_with_popups();
        let other = create(w, c, t, atom, WS_OVERLAPPEDWINDOW, &mut pump).unwrap();
        let mut a = args(atom, WS_POPUP);
        a.parent = Some(other);
        let foreign = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        Windows::show_window(&mut pump.on(w, c), foreign, SW_SHOWNA).unwrap();
        pump.events.clear();
        Windows::show_owned_popups(&mut pump.on(w, c), owner, false).unwrap();
        assert!(w.at(foreign).is_visible());
        assert!(!pump.sends().iter().any(|&(t, _)| t == foreign));

        let mut pump = Rec::new(t);
        let (_, _, child) = child_in_client(w, c, t, atom, &mut pump);
        pump.events.clear();
        Windows::show_owned_popups(&mut pump.on(w, c), child, false).unwrap();
        assert!(pump.events.is_empty());
        let _ = shown;
    }
}
