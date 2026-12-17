//! What SetWindowPos does to the screen, as Windows 2000's zzzSetWindowPos and zzzBltValidBits do
//! it: the window's bits kept or copied, what it cannot keep invalidated, what it uncovered given
//! to the windows beneath, and the desktop's part painted.
//!
//! The window's visible part (its window rectangle less what is above it, on the screen) is taken
//! before the change ([`Windows::visible_part`]) and after it. Then:
//!
//! - the bits kept: a top-level window only moved (no SWP_NOCOPYBITS) has the bits of its old
//!   visible part copied on the screen to its new place, where they show; a window whose place did
//!   not change (a z-order change) keeps the bits that still show. A child, or a window resized,
//!   keeps none: it is painted again whole (Windows 2000 copies a child's bits too, and a resized
//!   window's as WM_NCCALCSIZE's valid rectangles say; F2K's window manager keeps that for later,
//!   the copy of a top-level window being what a drag by the caption shows);
//! - the window's new visible part less the bits kept is invalidated (erased, its frame painted
//!   where it reaches outside the client area, its children reached invalidated whole);
//! - its old visible part less its new one is uncovered: each shown top-level window beneath, top
//!   first, is invalidated over its part of it, and what no window covers is the desktop's, painted
//!   at once with COLOR_DESKTOP ([`fill_desktop`]). Windows 2000's desktop window paints itself on
//!   its own thread's message loop (its WM_ERASEBKGND: the desktop's color, no wallpaper here);
//!   F2K's desktop window belongs to the window manager's own thread, which runs no message loop,
//!   so the window manager paints it where it is uncovered, under its lock.
//!
//! SWP_NOREDRAW leaves the screen as it is for a move, a size or a z-order change; a hide always
//! uncovers what the window covered.
//!
//! PaintDesktop's service ([`paint_desktop`]) paints the same background into a DC the caller
//! names, instead of into the screen where a window was uncovered.

use rtl::gdi::Rect;
use rtl::user::WS_VISIBLE;
use rtl::window::{SWP_NOCOPYBITS, SWP_NOREDRAW};

use super::*;
use crate::nt::call::{Handle, NtCall, NtResult, UserPtr};
use crate::status::STATUS_SUCCESS;
use crate::win32k::paint::{self, Clipping};
use crate::win32k::region::OwnedRegion;

/// A window's place on the screen before a position change: whether it showed, and its visible
/// part then.
pub(super) struct Before {
    shown: bool,
    visible: OwnedRegion,
}

/// What a change does to the window's own pixels and to what was under it (screen coordinates).
#[derive(Debug)]
pub(super) struct Plan {
    /// The bits kept, at their new place: copied there by (`dx`, `dy`) when the window moved.
    pub copied: OwnedRegion,
    pub dx: i32,
    pub dy: i32,
    /// The window's own area to paint again.
    pub invalid: OwnedRegion,
    /// What the window uncovered.
    pub exposed: OwnedRegion,
}

/// What `keep` makes of `a` and `b`; `fallback` when the pool has no room for it.
fn combined(
    a: &[Rect],
    b: &[Rect],
    keep: fn(bool, bool) -> bool,
    fallback: impl FnOnce() -> OwnedRegion,
) -> OwnedRegion {
    OwnedRegion::combined(a, b, keep).unwrap_or_else(fallback)
}

/// A copy of `region`; its box when the pool has no room for it.
fn copy_of(region: &OwnedRegion) -> OwnedRegion {
    region
        .duplicate()
        .unwrap_or_else(|| OwnedRegion::rect(region.bounds()))
}

/// The change from the visible part `before` to `after`, the window moved by (`dx`, `dy`), its
/// bits kept where `keep` allows it. When the pool has no room for a step, the window keeps no
/// bits and paints its whole visible part; what it uncovered is then its whole old part (the
/// windows beneath painting more, never less).
pub(super) fn plan(
    before: &OwnedRegion,
    after: &OwnedRegion,
    dx: i32,
    dy: i32,
    keep: bool,
) -> Plan {
    let copied = if keep {
        OwnedRegion::moved(before.rects(), dx, dy)
            .and_then(|moved| OwnedRegion::combined(moved.rects(), after.rects(), |a, b| a && b))
            .unwrap_or_else(OwnedRegion::empty)
    } else {
        OwnedRegion::empty()
    };
    let (copied, invalid) =
        match OwnedRegion::combined(after.rects(), copied.rects(), |a, b| a && !b) {
            Some(invalid) => (copied, invalid),
            None => (OwnedRegion::empty(), copy_of(after)),
        };
    let exposed = combined(
        before.rects(),
        after.rects(),
        |a, b| a && !b,
        || copy_of(before),
    );
    Plan {
        copied,
        dx,
        dy,
        invalid,
        exposed,
    }
}

impl Windows {
    /// The window's visible part on the screen: its window rectangle within its ancestors' client
    /// areas, less the siblings above it as its WS_CLIPSIBLINGS says and the top-level windows
    /// above its own, cut to the screen; empty for a window not shown.
    pub(super) fn visible_part(&self, window: WindowId) -> OwnedRegion {
        if !paint::is_shown(self, window) {
            return OwnedRegion::empty();
        }
        let clip = Clipping {
            children: false,
            ..Clipping::style(self, window, true)
        };
        let visible = paint::visible_region(self, window, clip);
        let screen = crate::win32k::display::screen_rect();
        combined(
            visible.rects(),
            core::slice::from_ref(&screen),
            |a, b| a && b,
            || OwnedRegion::rect(visible.bounds().intersect(screen)),
        )
    }

    /// The window's place before a position change ([`Windows::repaint_after`]).
    pub(super) fn before_change(&self, window: WindowId) -> Before {
        let shown = paint::is_shown(self, window);
        let visible = if shown {
            self.visible_part(window)
        } else {
            OwnedRegion::empty()
        };
        Before { shown, visible }
    }

    /// The screen after a position change of `window` (see the module notes): it moved by (`dx`,
    /// `dy`), `sized`, under the SWP_ `flags`. Answers whether the window's frame is to be painted
    /// (its WM_NCPAINT the caller's to send).
    pub(super) fn repaint_after(
        &mut self,
        window: WindowId,
        before: Before,
        (dx, dy): (i32, i32),
        sized: bool,
        flags: u32,
    ) -> bool {
        if !before.shown {
            return false;
        }
        let shown = paint::is_shown(self, window);
        if shown && flags & SWP_NOREDRAW != 0 {
            return false;
        }
        let after = self.visible_part(window);
        let top_level = self.parent_of(window).is_some()
            && self.parent_of(window) == self.desktop_roots(window).0;
        let moved = (dx, dy) != (0, 0);
        let keep = shown && !sized && (!moved || top_level && flags & SWP_NOCOPYBITS == 0);
        let plan = plan(&before.visible, &after, dx, dy, keep);
        if moved && !plan.copied.is_empty() {
            move_bits(&plan.copied, dx, dy);
        }
        let frame = shown
            && !plan.invalid.is_empty()
            && paint::invalidate_screen(self, window, plan.invalid.rects());
        let desktop = self.expose(&plan.exposed, window);
        fill_desktop(&desktop);
        frame
    }

    /// The screen region `area` uncovered by `gone`: each shown top-level window of its desktop,
    /// top first, invalidated over its part of what is left of the area (its frame painted with
    /// its next WM_PAINT where the part reaches it), `gone` taking its part without being
    /// invalidated. Answers what is left: the desktop's part.
    pub(super) fn expose(&mut self, area: &OwnedRegion, gone: WindowId) -> OwnedRegion {
        let Some(desktop) = self.desktop_roots(gone).0 else {
            return OwnedRegion::empty();
        };
        let mut left = copy_of(area);
        let mut at = self.first_child(desktop);
        while let Some(window) = at {
            at = self.next_sibling(window);
            if left.is_empty() {
                break;
            }
            let rect = self.window_rect(window);
            if self.window_style(window) & WS_VISIBLE == 0
                || rect.intersect(left.bounds()).is_empty()
            {
                continue;
            }
            let one = core::slice::from_ref(&rect);
            if window != gone {
                let part = combined(
                    left.rects(),
                    one,
                    |a, b| a && b,
                    || OwnedRegion::rect(left.bounds().intersect(rect)),
                );
                if !part.is_empty() && paint::invalidate_screen(self, window, part.rects()) {
                    paint::invalidate_frame(self, window);
                }
            }
            // No room to take the window out: the desktop paints nothing, never over a window.
            let Some(rest) = OwnedRegion::combined(left.rects(), one, |a, b| a && !b) else {
                return OwnedRegion::empty();
            };
            left = rest;
        }
        left
    }
}

/// The screen's `region` (banded rectangles) given the bits that were (`dx`, `dy`) away from it: a
/// screen-to-screen blit, the pointer kept out of it.
#[cfg(target_arch = "x86")]
fn move_bits(region: &OwnedRegion, dx: i32, dy: i32) {
    use crate::win32k::blit::{blit, Blit, Source};

    /// BitBlt's plain copy (wingdi.h's SRCCOPY).
    const SRCCOPY: u32 = 0x00CC_0020;
    let at = region.bounds();
    let job = Blit {
        x: at.left,
        y: at.top,
        width: at.width(),
        height: at.height(),
        source_x: at.left - dx,
        source_y: at.top - dy,
        source_width: at.width(),
        source_height: at.height(),
        clip: region.clip(),
        rop: SRCCOPY,
        mode: 0,
        text: 0,
        background: 0,
        source_background: 0,
    };
    crate::win32k::pointer::with_screen(|screen| blit(screen, Source::Same, None, &job));
}

/// The host builds have no screen.
#[cfg(not(target_arch = "x86"))]
fn move_bits(_: &OwnedRegion, _: i32, _: i32) {}

/// The desktop's `region` (screen coordinates) painted with COLOR_DESKTOP's color, the pointer
/// kept out of it: the desktop background's fill.
#[cfg(target_arch = "x86")]
fn fill_desktop(region: &OwnedRegion) {
    use crate::win32k::raster::{pat_blt, screen_rgb, Pattern};

    if region.is_empty() {
        return;
    }
    let color = crate::win32k::display::sys_color(rtl::display::COLOR_DESKTOP).unwrap_or(0);
    let pattern = Pattern::Solid(screen_rgb(color));
    crate::win32k::pointer::with_screen(|screen| {
        pat_blt(
            screen,
            region.clip(),
            region.bounds(),
            rtl::gdi::PATCOPY,
            Some(&pattern),
        );
    });
}

/// The host builds have no screen.
#[cfg(not(target_arch = "x86"))]
fn fill_desktop(_: &OwnedRegion) {}

// --- The services --------------------------------------------------------------------------------

/// NtUserPaintDesktop(Dc, Painted): the desktop's background painted into the DC `dc` names:
/// COLOR_DESKTOP's color (no wallpaper) over the DC's whole area, clipped to its final region, as
/// [`fill_desktop`] paints the screen; 1 into `painted`. A memory DC answers 0 — its bitmap is no
/// desktop — with the call still succeeding, so the last error stays as it was;
/// STATUS_INVALID_HANDLE for a handle that names no DC.
#[cfg(target_arch = "x86")]
pub fn paint_desktop(call: &mut NtCall, dc: Handle, painted: UserPtr<u32>) -> NtResult {
    let (_reference, dc) = crate::win32k::dc::dc_of(call, dc)?;
    if dc.memory {
        painted.write(0)?;
        return Ok(STATUS_SUCCESS);
    }
    let color = crate::win32k::display::sys_color(rtl::display::COLOR_DESKTOP).unwrap_or(0);
    let pattern = crate::win32k::raster::Pattern::Solid(crate::win32k::raster::screen_rgb(color));
    let area = Rect::new(
        dc.origin.0,
        dc.origin.1,
        dc.origin.0 + dc.extent.0,
        dc.origin.1 + dc.extent.1,
    );
    crate::win32k::bitmap::with_surface(&dc, |surface| {
        crate::win32k::raster::pat_blt(surface, dc.clip(), area, rtl::gdi::PATCOPY, Some(&pattern))
    });
    painted.write(1)?;
    Ok(STATUS_SUCCESS)
}

/// The host builds have no DCs.
#[cfg(not(target_arch = "x86"))]
pub fn paint_desktop(_: &mut NtCall, _: Handle, _: UserPtr<u32>) -> NtResult {
    Err(crate::status::STATUS_INVALID_HANDLE)
}

#[cfg(test)]
mod tests {
    use rtl::user::{WS_BORDER, WS_CHILD, WS_POPUP};
    use rtl::window::{SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER};

    use super::*;
    use crate::sched::thread::ThreadId;
    use crate::win32k::class;
    use crate::win32k::paint::{begin_validate, update_of, update_region_of};
    use crate::win32k::window::testkit::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect::new(left, top, right, bottom)
    }

    fn region(rects: &[Rect]) -> OwnedRegion {
        OwnedRegion::of_rects(rects).unwrap()
    }

    /// A shown window of `style` at `place` (x, y, cx, cy; its parent's client coordinates for a
    /// child), made last (the top of its siblings), its update region validated.
    #[allow(clippy::too_many_arguments)]
    fn window(
        w: &mut Windows,
        c: &mut class::Registry,
        t: ThreadId,
        pump: &mut Rec,
        atom: class::Atom,
        style: u32,
        parent: Option<WindowId>,
        (x, y, cx, cy): (i32, i32, i32, i32),
    ) -> WindowId {
        let mut a = args(atom, style | WS_VISIBLE);
        (a.x, a.y, a.cx, a.cy) = (x, y, cx, cy);
        a.parent = parent;
        let id = Windows::create_window_ex(&mut pump.on(w, c), t, &a).unwrap();
        begin_validate(w, id);
        id
    }

    /// The window's update region (client coordinates), empty for none.
    fn update(w: &Windows, id: WindowId) -> Vec<Rect> {
        update_region_of(w, id).map_or(vec![], |r| r.rects().to_vec())
    }

    fn move_to(
        w: &mut Windows,
        c: &mut class::Registry,
        pump: &mut Rec,
        id: WindowId,
        x: i32,
        y: i32,
        flags: u32,
    ) {
        Windows::set_window_pos(
            &mut pump.on(w, c),
            id,
            InsertAfter::Top,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | flags,
        )
        .unwrap();
    }

    /// A move of a window wholly on the screen with nothing above it: its bits copied whole, none
    /// of it to paint again; what it left is the old rectangle less the new one.
    #[test]
    fn a_move_copies_the_bits_and_uncovers_what_it_left() {
        let before = region(&[rect(100, 80, 400, 280)]);
        let after = region(&[rect(140, 100, 440, 300)]);
        let p = plan(&before, &after, 40, 20, true);
        assert_eq!(p.copied.rects(), [rect(140, 100, 440, 300)]);
        assert!(p.invalid.is_empty());
        assert_eq!(
            p.exposed.rects(),
            [rect(100, 80, 400, 100), rect(100, 100, 140, 280)]
        );
        assert_eq!((p.dx, p.dy), (40, 20));
    }

    /// A move from partly off the screen, or from under another window: only the bits that showed
    /// are copied, the rest of the new place is painted again.
    #[test]
    fn only_the_bits_that_showed_are_copied() {
        // Its left 50 pixels were off the screen (the visible part starts at 0).
        let before = region(&[rect(0, 0, 150, 100)]);
        let after = region(&[rect(50, 0, 250, 100)]);
        let p = plan(&before, &after, 100, 0, true);
        assert_eq!(p.copied.rects(), [rect(100, 0, 250, 100)]);
        assert_eq!(p.invalid.rects(), [rect(50, 0, 100, 100)]);
        assert_eq!(p.exposed.rects(), [rect(0, 0, 50, 100)]);
    }

    /// No bits kept (a resize, a child, SWP_NOCOPYBITS): the whole new visible part is painted
    /// again; a z-order change keeps the bits that still show and paints what it uncovered.
    #[test]
    fn without_a_copy_the_window_paints_whole() {
        let before = region(&[rect(0, 0, 100, 100)]);
        let after = region(&[rect(10, 0, 110, 100)]);
        let p = plan(&before, &after, 10, 0, false);
        assert!(p.copied.is_empty());
        assert_eq!(p.invalid.rects(), [rect(10, 0, 110, 100)]);
        assert_eq!(p.exposed.rects(), [rect(0, 0, 10, 100)]);

        // Raised: its part under another window (40..100) shows now.
        let before = region(&[rect(0, 0, 40, 100)]);
        let after = region(&[rect(0, 0, 100, 100)]);
        let p = plan(&before, &after, 0, 0, true);
        assert_eq!(p.copied.rects(), [rect(0, 0, 40, 100)]);
        assert_eq!(p.invalid.rects(), [rect(40, 0, 100, 100)]);
        assert!(p.exposed.is_empty());
    }

    /// What is uncovered goes to the shown top-level windows beneath, top first, each its own part
    /// of what is left; the rest is the desktop's.
    #[test]
    fn the_windows_beneath_take_their_parts_and_the_desktop_the_rest() {
        let (w, c, t, atom, _, _) = setup();
        let mut pump = Rec::new(t);
        let low = window(w, c, t, &mut pump, atom, WS_POPUP, None, (0, 0, 200, 100));
        let mid = window(w, c, t, &mut pump, atom, WS_POPUP, None, (50, 0, 100, 100));
        let hidden = window(w, c, t, &mut pump, atom, WS_POPUP, None, (0, 0, 640, 480));
        w.set_visible_for_tests(hidden, false);
        let gone = window(w, c, t, &mut pump, atom, WS_POPUP, None, (300, 300, 10, 10));
        let left = w.expose(&region(&[rect(0, 0, 300, 50)]), gone);
        assert_eq!(left.rects(), [rect(200, 0, 300, 50)], "the desktop's part");
        assert_eq!(update(w, mid), [rect(0, 0, 100, 50)]);
        assert_eq!(
            update(w, low),
            [rect(0, 0, 50, 50), rect(150, 0, 200, 50)],
            "less what the window above it took"
        );
        assert_eq!(update(w, hidden), []);
        assert_eq!(update_of(w, low).map(|(_, erase)| erase), Some(true));
    }

    /// MoveWindow of a shown top-level window over another: its bits copied, nothing of it to
    /// paint; the window beneath invalidated where it is uncovered, erased; nothing with
    /// SWP_NOREDRAW; with SWP_NOCOPYBITS the window is invalidated whole.
    #[test]
    fn a_moved_window_uncovers_the_one_beneath() {
        let (w, c, t, atom, _, _) = setup();
        let mut pump = Rec::new(t);
        let low = window(w, c, t, &mut pump, atom, WS_POPUP, None, (0, 0, 300, 200));
        let top = window(
            w,
            c,
            t,
            &mut pump,
            atom,
            WS_POPUP,
            None,
            (100, 50, 100, 100),
        );
        move_to(w, c, &mut pump, top, 150, 50, 0);
        assert_eq!(update(w, top), []);
        assert_eq!(update(w, low), [rect(100, 50, 150, 150)]);

        begin_validate(w, low);
        move_to(w, c, &mut pump, top, 200, 50, SWP_NOREDRAW);
        assert_eq!((update(w, top), update(w, low)), (vec![], vec![]));

        move_to(w, c, &mut pump, top, 210, 50, SWP_NOCOPYBITS);
        assert_eq!(update(w, top), [rect(0, 0, 100, 100)]);
        assert_eq!(update(w, low), [rect(200, 50, 210, 150)]);
    }

    /// A hidden window uncovers only what showed of it: a window beneath is invalidated where the
    /// hidden one covered it and nothing above covers it.
    #[test]
    fn a_hidden_window_uncovers_its_visible_part() {
        let (w, c, t, atom, _, _) = setup();
        let mut pump = Rec::new(t);
        let low = window(w, c, t, &mut pump, atom, WS_POPUP, None, (0, 0, 300, 200));
        let mid = window(
            w,
            c,
            t,
            &mut pump,
            atom,
            WS_POPUP,
            None,
            (100, 50, 100, 100),
        );
        let top = window(
            w,
            c,
            t,
            &mut pump,
            atom,
            WS_POPUP,
            None,
            (150, 50, 200, 100),
        );
        let flags = SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        Windows::set_window_pos(&mut pump.on(w, c), mid, InsertAfter::Top, 0, 0, 0, 0, flags)
            .unwrap();
        assert_eq!(update(w, low), [rect(100, 50, 150, 150)]);
        assert_eq!(update(w, top), []);
    }

    /// A window raised above another paints what the other covered of it; the other, now under
    /// it, paints nothing.
    #[test]
    fn a_raised_window_paints_what_it_uncovers_of_itself() {
        let (w, c, t, atom, _, _) = setup();
        let mut pump = Rec::new(t);
        let low = window(w, c, t, &mut pump, atom, WS_POPUP, None, (0, 0, 300, 200));
        let top = window(
            w,
            c,
            t,
            &mut pump,
            atom,
            WS_POPUP,
            None,
            (100, 50, 100, 100),
        );
        Windows::set_window_pos(
            &mut pump.on(w, c),
            low,
            InsertAfter::Top,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
        .unwrap();
        assert_eq!(w.first_child(w.parent_of(low).unwrap()), Some(low));
        assert_eq!(update(w, low), [rect(100, 50, 200, 150)]);
        assert_eq!(update(w, top), []);
    }

    /// A child moved in its parent: painted again whole (no copy for a child), and its parent
    /// invalidated where it was; a framed window moved partly off the screen has its frame to
    /// paint where its copy could not reach.
    #[test]
    fn a_moved_child_paints_whole_and_its_parent_where_it_was() {
        let (w, c, t, atom, _, _) = setup();
        let mut pump = Rec::new(t);
        let parent = window(w, c, t, &mut pump, atom, WS_POPUP, None, (0, 0, 300, 200));
        let child = window(
            w,
            c,
            t,
            &mut pump,
            atom,
            WS_CHILD,
            Some(parent),
            (10, 10, 50, 50),
        );
        begin_validate(w, parent);
        move_to(w, c, &mut pump, child, 30, 10, 0);
        assert_eq!(update(w, child), [rect(0, 0, 50, 50)]);
        assert_eq!(update(w, parent), [rect(10, 10, 30, 60)]);

        pump.nccalc_inset = 1;
        let framed = window(
            w,
            c,
            t,
            &mut pump,
            atom,
            WS_POPUP | WS_BORDER,
            None,
            (-20, 300, 100, 100),
        );
        let before = w.visible_part(framed);
        assert_eq!(before.rects(), [rect(0, 300, 80, 400)], "cut to the screen");
        let frame = w.repaint_after(framed, w.before_change(framed), (0, 0), false, 0);
        assert!(!frame, "no change, nothing to paint");
        let moved = Windows::before_change(w, framed);
        w.at_mut(framed).window_rect = rect(20, 300, 120, 400);
        w.at_mut(framed).client_rect = rect(21, 301, 119, 399);
        assert!(
            w.repaint_after(framed, moved, (40, 0), false, 0),
            "its frame"
        );
        assert_eq!(update(w, framed), [rect(0, 0, 19, 98)]);
    }
}
