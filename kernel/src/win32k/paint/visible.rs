//! Visible regions: what a window's DC is clipped to.

use super::*;

/// What a window's DC is clipped by beyond its area: GetDCEx's DCX_CLIPCHILDREN and
/// DCX_CLIPSIBLINGS, the window's WS_CLIPCHILDREN and WS_CLIPSIBLINGS for DCX_USESTYLE (GetDC's,
/// GetWindowDC's and BeginPaint's), and whether the DC is of the window rectangle (DCX_WINDOW).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clipping {
    pub whole: bool,
    pub children: bool,
    pub siblings: bool,
}

impl Clipping {
    /// The window's own clipping (DCX_USESTYLE): its WS_CLIPCHILDREN and WS_CLIPSIBLINGS.
    pub fn style(windows: &Windows, window: WindowId, whole: bool) -> Clipping {
        let style = windows.window_style(window);
        Clipping {
            whole,
            children: style & WS_CLIPCHILDREN != 0,
            siblings: style & WS_CLIPSIBLINGS != 0,
        }
    }
}

/// The window's visible region, screen coordinates: its client area (its window rectangle with
/// `clip.whole`) within each ancestor's client area, less
///
/// - its shown children's window rectangles, with `clip.children` (WS_CLIPCHILDREN): without it the
///   parent draws over its children, which paint again after it ([`invalidate_region`]);
/// - its shown siblings' above it, with `clip.siblings` (WS_CLIPSIBLINGS), and each ancestor's
///   shown siblings above it when that ancestor has WS_CLIPSIBLINGS, up to the top-level window;
/// - the shown top-level windows above its top-level window, always: Windows 2000's top-level
///   windows clip one another. What a move, a size, a hide or a z-order change uncovers is
///   repainted ([`crate::win32k::window`]'s SetWindowPos).
///
/// When the pool has no room for a cut, the region is left without it (the window may draw more
/// than it should, never less).
pub fn visible_region(windows: &Windows, window: WindowId, clip: Clipping) -> OwnedRegion {
    // A window that is not shown has no visible region: its DC answers CLR_INVALID everywhere.
    if !is_shown(windows, window) {
        return OwnedRegion::empty();
    }
    let (desktop, message) = windows.desktop_roots(window);
    let own = if clip.whole {
        windows.window_rect(window)
    } else {
        windows.client_rect(window)
    };
    // The area within every ancestor's client area.
    let mut area = own;
    let mut at = window;
    while let Some(parent) = windows.parent_of(at) {
        if Some(parent) == desktop
            || Some(parent) == message
            || windows.window_style(at) & WS_CHILD == 0
        {
            break;
        }
        area = area.intersect(windows.client_rect(parent));
        at = parent;
    }
    let mut region = OwnedRegion::rect(area);
    let cut = |region: &mut OwnedRegion, rect: Rect| {
        if region.is_empty() || rect.intersect(region.bounds()).is_empty() {
            return;
        }
        if let Some(left) = OwnedRegion::combined(region.rects(), rect_rects(&rect), |a, b| a && !b)
        {
            *region = left;
        }
    };
    if clip.children {
        let mut child = windows.first_child(window);
        while let Some(c) = child {
            if windows.window_style(c) & WS_VISIBLE != 0 {
                cut(&mut region, windows.window_rect(c));
            }
            child = windows.next_sibling(c);
        }
    }
    let mut at = window;
    let mut siblings = clip.siblings;
    while let Some(parent) = windows.parent_of(at) {
        if Some(parent) == desktop
            || Some(parent) == message
            || windows.window_style(at) & WS_CHILD == 0
        {
            break;
        }
        if siblings {
            let mut above = windows.first_child(parent);
            while let Some(s) = above {
                if s == at {
                    break;
                }
                if windows.window_style(s) & WS_VISIBLE != 0 {
                    cut(&mut region, windows.window_rect(s));
                }
                above = windows.next_sibling(s);
            }
        }
        at = parent;
        siblings = windows.window_style(at) & WS_CLIPSIBLINGS != 0;
    }
    // The top-level window it is or is in: cut by every shown top-level window above it, whatever
    // its style (Windows 2000 gives every top-level window WS_CLIPSIBLINGS).
    if let Some(desktop) = desktop.filter(|&d| windows.parent_of(at) == Some(d)) {
        let mut above = windows.first_child(desktop);
        while let Some(s) = above {
            if s == at {
                break;
            }
            if windows.window_style(s) & WS_VISIBLE != 0 {
                cut(&mut region, windows.window_rect(s));
            }
            above = windows.next_sibling(s);
        }
    }
    region
}

#[cfg(test)]
mod tests {
    use rtl::user::WS_CLIPSIBLINGS;

    use super::*;
    use crate::win32k::paint::tests::{child_of, shown};
    use crate::win32k::queue::rig::*;
    use crate::win32k::window::WindowManager;

    /// The visible regions: a window's client area within its parent's client area; less its
    /// shown children only with WS_CLIPCHILDREN (DCX_CLIPCHILDREN); less its shown siblings
    /// above it only with WS_CLIPSIBLINGS, never those below; a window DC's (DCX_WINDOW) its whole
    /// rectangle; every window less the shown top-level windows above its own, whatever its style.
    #[test]
    fn visible_regions_follow_the_clipping_styles() {
        let (m, atom) = manager();
        let t = thread(m, 1, 0x100);
        let (parent, ph) = shown(m, atom, t, 0, 0);
        // Created first: the top of the z-order, above `lower` (a new child goes under its
        // siblings, as a dialog's controls go, the first at the top).
        let upper = child_of(m, atom, t, ph, WS_CLIPSIBLINGS, (60, 30, 100, 50), 2);
        let lower = child_of(m, atom, t, ph, WS_CLIPSIBLINGS, (10, 10, 100, 50), 2);
        assert_eq!(m.windows.first_child(parent), Some(upper));
        let hidden = child_of(m, atom, t, ph, 0, (200, 100, 20, 20), 0);
        m.windows.set_visible_for_tests(hidden, false);
        let vis = |m: &WindowManager, w, clip| visible_region(&m.windows, w, clip).rects().to_vec();
        let plain = |whole| Clipping {
            whole,
            children: false,
            siblings: false,
        };

        assert_eq!(vis(m, parent, plain(false)), [Rect::new(0, 0, 320, 200)]);
        assert_eq!(
            vis(
                m,
                parent,
                Clipping {
                    children: true,
                    ..plain(false)
                }
            ),
            [
                Rect::new(0, 0, 320, 10),
                Rect::new(0, 10, 10, 30),
                Rect::new(110, 10, 320, 30),
                Rect::new(0, 30, 10, 60),
                Rect::new(160, 30, 320, 60),
                Rect::new(0, 60, 60, 80),
                Rect::new(160, 60, 320, 80),
                Rect::new(0, 80, 320, 200),
            ],
            "the shown children's window rectangles, not the hidden one's"
        );
        assert_eq!(
            vis(m, parent, Clipping::style(&m.windows, parent, false)),
            [Rect::new(0, 0, 320, 200)],
            "a top-level window alone"
        );
        assert_eq!(
            vis(m, lower, Clipping::style(&m.windows, lower, false)),
            [Rect::new(12, 12, 108, 30), Rect::new(12, 30, 60, 58)],
            "the lower child's client area less the upper one"
        );
        assert_eq!(
            vis(m, lower, plain(false)),
            [Rect::new(12, 12, 108, 58)],
            "without WS_CLIPSIBLINGS"
        );
        assert_eq!(
            vis(m, upper, Clipping::style(&m.windows, upper, true)),
            [Rect::new(60, 30, 160, 80)],
            "the upper child's window rectangle: nothing above it"
        );
        // A child past its parent's client area is cut to it.
        let past = child_of(m, atom, t, ph, 0, (300, 190, 50, 50), 0);
        assert_eq!(vis(m, past, plain(true)), [Rect::new(300, 190, 320, 200)]);

        // Another top-level window made over it, then a hidden one: the window and its children
        // are cut by the shown one whatever their styles, the one above by nothing.
        let (above, _) = shown(m, atom, t, 100, 0);
        let (gone, _) = shown(m, atom, t, 0, 100);
        m.windows.set_visible_for_tests(gone, false);
        assert_eq!(vis(m, parent, plain(false)), [Rect::new(0, 0, 100, 200)]);
        assert_eq!(vis(m, upper, plain(true)), [Rect::new(60, 30, 100, 80)]);
        assert_eq!(vis(m, above, plain(true)), [Rect::new(100, 0, 420, 200)]);
    }
}
