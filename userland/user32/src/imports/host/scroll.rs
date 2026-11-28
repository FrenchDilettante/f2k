//! A window's own scroll bars, as the kernel keeps them (rules in rtl::scroll).

use rtl::gdi::Rect;
use rtl::status::*;
use rtl::user::*;

use super::*;

/// The window's own bars: those a service set, else the default ones when its style asks for a
/// bar.
pub(super) fn host_bars(w: &HostWindow) -> Option<rtl::scroll::ScrollBars> {
    w.scroll.or_else(|| {
        (w.style & (WS_HSCROLL | WS_VSCROLL) != 0).then_some(rtl::scroll::ScrollBars::WINDOW)
    })
}

/// The style bit of a window's bar.
fn host_bar_bit(bar: i32) -> u32 {
    if bar == rtl::scroll::SB_HORZ {
        WS_HSCROLL
    } else {
        WS_VSCROLL
    }
}

pub unsafe extern "system" fn NtUserSetScrollInfo(
    window: usize,
    bar: i32,
    info: *const rtl::scroll::ScrollInfo,
    _redraw: u32,
    result: *mut u32,
) -> u32 {
    use rtl::scroll::*;
    // SAFETY: the caller's structure.
    let info = unsafe { info.read_unaligned() };
    wm(|wm| {
        let w = match wm.window(window) {
            Ok(w) => w,
            Err(status) => return status,
        };
        if info.mask & SIF_RANGE == 0 && host_bars(w).is_none() {
            return NtStatus::from_win32(rtl::winerror::ERROR_NO_SCROLLBARS).0;
        }
        let mut bars = host_bars(w).unwrap_or(ScrollBars::WINDOW);
        let set = set_parms(bars.bar_mut(bar), &info);
        let bit = host_bar_bit(bar);
        if set.changed && info.mask & SIF_DISABLENOSCROLL == 0 {
            if let Some(scrollable) = set.scrollable {
                if scrollable != (w.style & bit != 0) {
                    w.style ^= bit;
                }
            }
        }
        w.scroll = Some(bars);
        // SAFETY: the caller's out-pointer.
        unsafe { result.write(set.result as u32) };
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserShowScrollBar(window: usize, bar: i32, show: u32) -> u32 {
    use rtl::scroll::*;
    wm(|wm| {
        let w = match wm.window(window) {
            Ok(w) => w,
            Err(status) => return status,
        };
        let bits = match bar {
            SB_HORZ => WS_HSCROLL,
            SB_VERT => WS_VSCROLL,
            SB_BOTH => WS_HSCROLL | WS_VSCROLL,
            _ => return STATUS_INVALID_PARAMETER,
        };
        w.scroll = Some(host_bars(w).unwrap_or(ScrollBars::WINDOW));
        if show != 0 {
            w.style |= bits;
        } else {
            w.style &= !bits;
        }
        STATUS_SUCCESS
    })
}

pub unsafe extern "system" fn NtUserEnableScrollBar(
    window: usize,
    bar: u32,
    arrows: u32,
    result: *mut u32,
) -> u32 {
    use rtl::scroll::*;
    wm(|wm| {
        let w = match wm.window(window) {
            Ok(w) => w,
            Err(status) => return status,
        };
        let mut bars = host_bars(w).unwrap_or(ScrollBars::WINDOW);
        let (flags, changed) = enable_arrows(bars.flags, bar as i32, arrows);
        bars.flags = flags;
        w.scroll = Some(bars);
        // SAFETY: the caller's out-pointer.
        unsafe { result.write(changed as u32) };
        STATUS_SUCCESS
    })
}

#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn NtUserScrollWindowEx(
    window: usize,
    dx: i32,
    dy: i32,
    scroll: usize,
    clip: usize,
    _region: usize,
    _flags: u32,
    update: *mut Rect,
    result: *mut u32,
) -> u32 {
    // SAFETY: the caller's rectangles, when given.
    let read = |at: usize| (at != 0).then(|| unsafe { (at as *const Rect).read_unaligned() });
    let (scroll, clip) = (read(scroll), read(clip));
    wm(|wm| {
        let w = match wm.window(window) {
            Ok(w) => w,
            Err(status) => return status,
        };
        let client = Rect::new(0, 0, w.rect.width(), w.rect.height());
        let area = rtl::scroll::scroll_area(client, scroll, clip, dx, dy);
        // SAFETY: the caller's out-pointers.
        unsafe {
            update.write(area.bounds);
            result.write(area.complexity as u32);
        }
        STATUS_SUCCESS
    })
}
