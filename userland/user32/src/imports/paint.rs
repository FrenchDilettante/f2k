//! win32k's scroll bar, painting and DC services.

use rtl::gdi::Rect;
use rtl::scroll::ScrollInfo;
use rtl::status::{checked, written, NtStatus};

use super::{call_hwnd_param_lock, raw};

// --- win32k: the scroll bars

/// NtUserSetScrollInfo: `info` set on `window`'s own bar `bar`; the position (the old one with
/// SIF_RETURNOLDPOS).
pub fn set_scroll_info(
    window: usize,
    bar: i32,
    info: &ScrollInfo,
    redraw: bool,
) -> Result<i32, NtStatus> {
    // SAFETY: the kernel reads the local structure and writes the local answer.
    written(|result| unsafe { raw::NtUserSetScrollInfo(window, bar, info, redraw as u32, result) })
        .map(|result| result as i32)
}

/// NtUserShowScrollBar: `window`'s own bars `bar` shown or hidden.
pub fn show_scroll_bar(window: usize, bar: i32, show: bool) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserShowScrollBar(window, bar, show as u32) })
}

/// NtUserEnableScrollBar: the arrows of `window`'s own bars `bar` enabled or disabled; whether
/// they changed.
pub fn enable_scroll_bar(window: usize, bar: i32, arrows: u32) -> Result<bool, NtStatus> {
    // SAFETY: the kernel writes the local answer.
    written(|result| unsafe { raw::NtUserEnableScrollBar(window, bar as u32, arrows, result) })
        .map(|result| result != 0)
}

/// NtUserScrollWindowEx: `window`'s client area scrolled by `dx` and `dy` (the rectangles at
/// `scroll` and `clip` read by the kernel, zero for none), the uncovered region into `region`
/// (zero: none); the uncovered region's complexity and its box.
#[allow(clippy::too_many_arguments)]
pub fn scroll_window_ex(
    window: usize,
    dx: i32,
    dy: i32,
    scroll: usize,
    clip: usize,
    region: usize,
    flags: u32,
) -> Result<(i32, Rect), NtStatus> {
    let (mut result, mut update) = (0u32, Rect::EMPTY);
    // SAFETY: the kernel reads the rectangles through its fault-tolerant copies and writes the
    // locals.
    checked(unsafe {
        raw::NtUserScrollWindowEx(
            window,
            dx,
            dy,
            scroll,
            clip,
            region,
            flags,
            &raw mut update,
            &raw mut result,
        )
    })?;
    Ok((result as i32, update))
}

// --- win32k: painting

/// NtUserInvalidateRect: the rectangle at `rect` (zero: the client area) added to `window`'s update
/// region.
pub fn invalidate_rect(window: usize, rect: usize, erase: bool) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the rectangle through its fault-tolerant copies.
    checked(unsafe { raw::NtUserInvalidateRect(window, rect, erase as u32) })
}

/// NtUserValidateRect: the rectangle at `rect` (zero: all of it) taken out of `window`'s update
/// region.
pub fn validate_rect(window: usize, rect: usize) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the rectangle through its fault-tolerant copies.
    checked(unsafe { raw::NtUserValidateRect(window, rect) })
}

/// NtUserInvalidateRgn: the region `region` (zero: the client area) added to `window`'s update
/// region.
pub fn invalidate_rgn(window: usize, region: usize, erase: bool) -> Result<(), NtStatus> {
    // SAFETY: no memory changes hands.
    checked(unsafe { raw::NtUserInvalidateRgn(window, region, erase as u32) })
}

/// NtUserRedrawWindow: RedrawWindow's invalidations and validations of `window` (the rectangle at
/// `rect`, or the region `region`, or the client area for neither) and its WM_PAINT sends.
pub fn redraw_window(
    window: usize,
    rect: usize,
    region: usize,
    flags: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the rectangle through its fault-tolerant copies.
    checked(unsafe { raw::NtUserRedrawWindow(window, rect, region, flags) })
}

/// NtUserCallHwndParamLock's ValidateRgn: the region `region` (zero: all of it) taken out of
/// `window`'s update region.
pub fn validate_rgn(window: usize, region: usize) -> Result<(), NtStatus> {
    call_hwnd_param_lock(
        window,
        region as u32,
        rtl::user::HWND_PARAM_LOCK_VALIDATE_RGN,
    )
    .map(|_| ())
}

/// NtUserGetUpdateRgn: `region` made a copy of `window`'s update region; its complexity, and
/// the pending painting handed over (asked with `erase`): rtl::user's UPDATE_ERASE and
/// UPDATE_FRAME.
pub fn update_rgn(window: usize, region: usize, erase: bool) -> Result<(i32, u32), NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    let result: u32 =
        written(|result| unsafe { raw::NtUserGetUpdateRgn(window, region, erase as u32, result) })?;
    Ok((
        (result & 0xFFFF) as u16 as i16 as i32,
        (result >> 16) & (rtl::user::UPDATE_ERASE | rtl::user::UPDATE_FRAME),
    ))
}

/// NtUserGetUpdateRect: `window`'s update region's box into the RECT at `rect` (zero: none), its
/// answer bits (rtl::user's UPDATE_*).
pub fn update_rect(window: usize, rect: usize, erase: bool) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the rectangle through its fault-tolerant copies, and the bits into
    // the local.
    written(|bits| unsafe { raw::NtUserGetUpdateRect(window, rect, erase as u32, bits) })
}

/// NtUserBeginPaint: the PAINTSTRUCT at `paint` filled, its DC made, `window` validated.
pub fn begin_paint(window: usize, paint: usize) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the structure through its fault-tolerant copies.
    checked(unsafe { raw::NtUserBeginPaint(window, paint) })
}

/// NtUserEndPaint: the DC of the PAINTSTRUCT at `paint` released.
pub fn end_paint(window: usize, paint: usize) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the structure through its fault-tolerant copies.
    checked(unsafe { raw::NtUserEndPaint(window, paint) })
}

/// NtUserPaintDesktop: the desktop's background painted into `dc`; whether it was (0 for a
/// memory DC, the call still succeeding).
pub fn paint_desktop(dc: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    written(|painted| unsafe { raw::NtUserPaintDesktop(dc, painted) })
}

// --- win32k: DCs

/// NtUserGetDC: a DC of `window` (zero: the screen).
pub fn get_dc(window: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the handle into the local.
    written(|dc| unsafe { raw::NtUserGetDC(window, dc) })
}

/// NtUserGetDCEx: a DC of `window` with GetDCEx's region and flags.
pub fn get_dc_ex(window: usize, region: usize, flags: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the handle into the local.
    written(|dc| unsafe { raw::NtUserGetDCEx(window, region, flags, dc) })
}

/// NtUserGetWindowDC: a DC of `window`'s whole rectangle.
pub fn get_window_dc(window: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the handle into the local.
    written(|dc| unsafe { raw::NtUserGetWindowDC(window, dc) })
}
