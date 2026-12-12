//! ShowOwnedPopups' walk over a window's owned pop-ups.

use rtl::user::{SW_PARENTCLOSING, SW_PARENTOPENING, WM_SHOWWINDOW};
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
    use rtl::user::{WM_WINDOWPOSCHANGED, WM_WINDOWPOSCHANGING, WS_OVERLAPPEDWINDOW, WS_POPUP};
    use rtl::window::SW_SHOWNA;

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
