//! The desktop window's own background: the COLOR_BACKGROUND brush fill it paints where it is
//! invalidated, and over the screen when a display mode comes into being.
//!
//! The desktop window's thread is the window manager's own, which runs no message loop, so its
//! WM_PAINT and WM_ERASEBKGND are never processed: the window manager paints the desktop itself,
//! under its lock, where the desktop window is invalidated ([`fill_desktop_background`], from the
//! paint walk's [`super::add`]) and when the screen changes ([`crate::win32k::window`]'s
//! `display_changed`). What a moved or hidden window uncovers is painted the same way
//! ([`crate::win32k::window`]'s repaint). The color is the system color table's COLOR_DESKTOP
//! ([`desktop_color`]) — the default scheme's blue until SetSysColors changes it; the subset has
//! no wallpaper, so the brush fill is the whole policy.

use super::*;

/// Whether `window` is a desktop's root window (the desktop window itself, not the message
/// window or one of its children).
pub(crate) fn is_desktop_root(windows: &Windows, window: WindowId) -> bool {
    windows.desktop_roots(window).0 == Some(window)
}

/// The desktop's background color, from the system color table (COLOR_DESKTOP).
pub(crate) fn desktop_color() -> u32 {
    crate::win32k::display::sys_color(rtl::display::COLOR_DESKTOP).unwrap_or(0)
}

/// The screen region `region` (screen coordinates) filled with the desktop's background color,
/// the pointer kept out of it.
#[cfg(target_arch = "x86")]
pub(crate) fn fill_screen(region: &OwnedRegion) {
    use crate::win32k::raster::{pat_blt, screen_rgb, Pattern};

    if region.is_empty() {
        return;
    }
    let pattern = Pattern::Solid(screen_rgb(desktop_color()));
    crate::win32k::pointer::with_screen(|screen| {
        pat_blt(
            screen,
            region.clip(),
            region.bounds(),
            rtl::gdi::PATCOPY,
            Some(&pattern),
        )
    });
}

/// The host builds have no screen.
#[cfg(not(target_arch = "x86"))]
pub(crate) fn fill_screen(_: &OwnedRegion) {}

/// The desktop window's background painted where it is invalidated: `part` (the window's client
/// coordinates) cut to what of the desktop window shows — its client area less its shown
/// children, as its WS_CLIPCHILDREN clips its painting to — filled with the desktop's color.
/// Answers the region painted (screen coordinates); the host builds paint no screen, so the
/// answer is what the tests pin.
pub(crate) fn fill_desktop_background(
    windows: &Windows,
    desktop: WindowId,
    part: &OwnedRegion,
) -> OwnedRegion {
    let client = windows.client_rect(desktop);
    let on_screen =
        OwnedRegion::moved(part.rects(), client.left, client.top).unwrap_or_else(|| {
            OwnedRegion::rect(part.bounds().saturating_offset(client.left, client.top))
        });
    let shown = visible_region(windows, desktop, Clipping::style(windows, desktop, false));
    let fill = OwnedRegion::combined(on_screen.rects(), shown.rects(), |a, b| a && b)
        .unwrap_or_else(|| OwnedRegion::rect(on_screen.bounds().intersect(shown.bounds())));
    fill_screen(&fill);
    fill
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win32k::paint::tests::shown;
    use crate::win32k::paint::{invalidate, update_of};
    use crate::win32k::queue::rig::*;

    /// The area of a region's rectangles.
    fn area(region: &OwnedRegion) -> i64 {
        region
            .rects()
            .iter()
            .map(|r| i64::from(r.width()) * i64::from(r.height()))
            .sum()
    }

    /// The desktop's background fill: the invalidated part cut to what of the desktop window
    /// shows — its client area less its shown children — and no update region left for the
    /// window manager's thread (which runs no message loop and would never paint it); an
    /// ordinary window keeps its record.
    #[test]
    fn the_desktop_paints_its_background_where_it_is_invalidated() {
        let (m, atom) = manager();
        let t = thread(m, 1, 0x100);
        let desktop = m.windows.thread_desktop_window(t).unwrap();
        let client = m.windows.client_rect(desktop);
        assert_eq!(client, Rect::new(0, 0, 640, 480));
        // A shown top-level window over part of the desktop.
        let (window, _) = shown(m, atom, t, 100, 100);
        let over = m.windows.window_rect(window);
        assert_eq!(over, Rect::new(100, 100, 420, 300));

        // The whole desktop invalidated: the fill is the screen less the window over it.
        let whole = OwnedRegion::rect(client);
        let fill = fill_desktop_background(&m.windows, desktop, &whole);
        assert_eq!(fill.bounds(), client);
        assert_eq!(area(&fill), 640 * 480 - 320 * 200);
        assert!(fill.rects().iter().all(|r| r.intersect(over).is_empty()));

        // Through the paint walk: an invalidation of the desktop window leaves no update region
        // for the window manager's thread, and the fill is the same region.
        invalidate(&mut m.windows, desktop, None, true);
        assert_eq!(update_of(&m.windows, desktop), None);
        let fill = fill_desktop_background(&m.windows, desktop, &whole);
        assert_eq!(area(&fill), 640 * 480 - 320 * 200);

        // A part invalidated: only that part, still less the window over it.
        let part = OwnedRegion::rect(Rect::new(0, 0, 200, 200));
        let fill = fill_desktop_background(&m.windows, desktop, &part);
        assert_eq!(area(&fill), 200 * 200 - 100 * 100);
        assert!(fill.rects().iter().all(|r| r.intersect(over).is_empty()));

        // An ordinary window invalidated keeps its update region.
        invalidate(&mut m.windows, window, None, true);
        assert!(update_of(&m.windows, window).is_some());

        // A hidden child does not cut the fill.
        m.windows.set_visible_for_tests(window, false);
        let fill = fill_desktop_background(&m.windows, desktop, &whole);
        assert_eq!(area(&fill), 640 * 480);
    }

    /// The desktop's color comes from the system color table: the default scheme's desktop blue,
    /// and the root test — the desktop window is a root, its children and the message window
    /// are not.
    #[test]
    fn the_desktop_color_is_the_tables() {
        assert_eq!(
            desktop_color(),
            crate::win32k::display::sys_color(rtl::display::COLOR_DESKTOP).unwrap()
        );
        // The default scheme's desktop blue (RGB 58, 110, 165 as a COLORREF).
        assert_eq!(desktop_color(), 0xA5_6E3A);

        let (m, atom) = manager();
        let t = thread(m, 1, 0x100);
        let desktop = m.windows.thread_desktop_window(t).unwrap();
        assert!(is_desktop_root(&m.windows, desktop));
        let (window, _) = shown(m, atom, t, 0, 0);
        assert!(!is_desktop_root(&m.windows, window));
    }
}
