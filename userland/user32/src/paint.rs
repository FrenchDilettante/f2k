//! The painting: InvalidateRect, ValidateRect, InvalidateRgn, ValidateRgn, GetUpdateRect,
//! GetUpdateRgn, BeginPaint and EndPaint, each over its win32k service ([`imports`]).
//!
//! The erase: Windows 2000's BeginPaint (and GetUpdateRect, asked to erase) sends WM_ERASEBKGND
//! itself. win32k cannot send it (it calls no user-mode code), so its services report the pending
//! erase and user32 sends the message here, with a DC of the window: PAINTSTRUCT's fErase then
//! says whether the procedure left the erase undone (it answered 0). The frame alike: a window
//! whose frame is to be painted (a child its parent's invalidation reached) gets WM_NCPAINT from
//! BeginPaint before the erase, win32k marking it in the PAINTSTRUCT's fRestore, which user32
//! clears.

use rtl::gdi::Rect;
use rtl::user::{
    PaintStruct,
    RDW_ERASENOW,
    RDW_UPDATENOW,
    UPDATE_ERASE,
    UPDATE_FRAME,
    UPDATE_NOT_EMPTY,
    WM_ERASEBKGND,
    WM_NCPAINT,
};

use crate::imports;
use crate::{answered, failed_with, message, Out};

/// InvalidateRect: the rectangle (client coordinates; NULL: the whole client area) added to the
/// window's update region, its background to be erased when `erase` says; TRUE, or FALSE with
/// 1400 for a handle naming no window. A null window invalidates every top-level window.
#[unsafe(export_name = "f2k_export_InvalidateRect")]
pub extern "system" fn invalidate_rect(window: usize, rect: *const Rect, erase: u32) -> u32 {
    answered(imports::invalidate_rect(window, rect as usize, erase != 0)).is_some() as u32
}

/// ValidateRect: the rectangle (NULL: all of it) taken out of the window's update region; TRUE,
/// or FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_ValidateRect")]
pub extern "system" fn validate_rect(window: usize, rect: *const Rect) -> u32 {
    answered(imports::validate_rect(window, rect as usize)).is_some() as u32
}

/// GetUpdateRect: the update region's box into the RECT (zeros for none; the RECT may be NULL);
/// with `erase`, a pending frame's painting and erase carried out ([`paint_handed_over`]). TRUE
/// when the region is not empty; FALSE, with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_GetUpdateRect")]
pub extern "system" fn get_update_rect(window: usize, rect: *mut Rect, erase: u32) -> u32 {
    let Some(bits) = answered(imports::update_rect(window, rect as usize, erase != 0)) else {
        return 0;
    };
    paint_handed_over(window, bits);
    (bits & UPDATE_NOT_EMPTY != 0) as u32
}

/// The painting win32k handed over (its answer bits): WM_NCPAINT for [`UPDATE_FRAME`], then
/// WM_ERASEBKGND with a DC of the window for [`UPDATE_ERASE`], as Windows 2000's GetUpdateRect
/// asked to erase sends them.
fn paint_handed_over(window: usize, bits: u32) {
    if bits & UPDATE_FRAME != 0 {
        let _ = message::send(window, WM_NCPAINT, 1, 0);
    }
    if bits & UPDATE_ERASE != 0 {
        if let Ok(dc) = imports::get_dc(window) {
            let _ = message::send(window, WM_ERASEBKGND, dc, 0);
            let _ = imports::delete_dc(dc as usize);
        }
    }
}

/// RedrawWindow: the window's update region changed as the RDW_* flags say (RDW_INVALIDATE,
/// RDW_ERASE, RDW_FRAME, RDW_INTERNALPAINT, RDW_VALIDATE, RDW_NOERASE, RDW_NOFRAME,
/// RDW_NOINTERNALPAINT; its children as RDW_ALLCHILDREN and RDW_NOCHILDREN say), over the rectangle
/// (client coordinates), else the region, else the client area; RDW_UPDATENOW's WM_PAINTs sent
/// before it returns; with RDW_ERASENOW alone, the window's pending frame and erase carried out
/// (WM_NCPAINT, WM_ERASEBKGND; its children's wait for its WM_PAINT, which paints over them). TRUE,
/// or FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_RedrawWindow")]
pub extern "system" fn redraw_window(
    window: usize,
    rect: *const Rect,
    region: usize,
    flags: u32,
) -> u32 {
    if answered(imports::redraw_window(window, rect as usize, region, flags)).is_none() {
        return 0;
    }
    if flags & RDW_ERASENOW != 0 && flags & RDW_UPDATENOW == 0 && window != 0 {
        if let Some(bits) = answered(imports::update_rect(window, 0, true)) {
            paint_handed_over(window, bits);
        }
    }
    1
}

/// InvalidateRgn: the region (client coordinates; NULL: the whole client area) added to the
/// window's update region, its background to be erased when `erase` says; TRUE, or FALSE with
/// 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_InvalidateRgn")]
pub extern "system" fn invalidate_rgn(window: usize, region: usize, erase: u32) -> u32 {
    answered(imports::invalidate_rgn(window, region, erase != 0)).is_some() as u32
}

/// ValidateRgn: the region (NULL: all of it) taken out of the window's update region; TRUE, or
/// FALSE with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_ValidateRgn")]
pub extern "system" fn validate_rgn(window: usize, region: usize) -> u32 {
    answered(imports::validate_rgn(window, region)).is_some() as u32
}

/// GetUpdateRgn: the region made a copy of the window's update region (client coordinates; the
/// empty region for none); with `erase`, a pending erase carried out as GetUpdateRect's. The
/// region's complexity; ERROR, with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_GetUpdateRgn")]
pub extern "system" fn get_update_rgn(window: usize, region: usize, erase: u32) -> i32 {
    let Some((complexity, bits)) = answered(imports::update_rgn(window, region, erase != 0)) else {
        return rtl::gdi::ERROR;
    };
    paint_handed_over(window, bits);
    complexity
}

/// BeginPaint: the window prepared for painting, its PAINTSTRUCT filled (the DC, clipped to the
/// update region; fErase; rcPaint, the region's box in client coordinates), the window validated,
/// a pending erase sent; the DC, or NULL with the last error (1400 for a handle naming no window).
///
/// # Safety
///
/// The caller's PAINTSTRUCT to fill, as for the platform's.
#[unsafe(export_name = "f2k_export_BeginPaint")]
pub unsafe extern "system" fn begin_paint(window: usize, paint: *mut PaintStruct) -> usize {
    // SAFETY: the caller's PAINTSTRUCT, or null (which the kernel refuses).
    let paint = unsafe { Out::optional(paint) };
    begin(window, paint)
}

/// BeginPaint's core, over the caller's PAINTSTRUCT (none: a null address, which the service
/// refuses as memory it cannot write).
fn begin(window: usize, mut paint: Option<Out<'_, PaintStruct>>) -> usize {
    let address = paint.as_mut().map_or(0, |paint| paint.as_ptr() as usize);
    answered(imports::begin_paint(window, address)).map_or(0, |()| {
        let Some(mut paint) = paint else {
            return 0;
        };
        let mut filled = paint.get();
        if filled.restore != 0 {
            // The frame first: win32k's BeginPaint marks it in fRestore, which is user32's.
            filled.restore = 0;
            paint.set(filled);
            let _ = message::send(window, WM_NCPAINT, 1, 0);
        }
        if filled.erase != 0 {
            let erased = message::send(window, WM_ERASEBKGND, filled.hdc, 0).unwrap_or(0);
            filled.erase = (erased == 0) as i32;
            paint.set(filled);
        }
        filled.hdc as usize
    })
}

/// EndPaint: the end of the painting, BeginPaint's DC released; TRUE, or FALSE with the last
/// error (1400 for a handle naming no window, 998 for a PAINTSTRUCT the call cannot read).
#[unsafe(export_name = "f2k_export_EndPaint")]
pub extern "system" fn end_paint(window: usize, paint: *const PaintStruct) -> u32 {
    answered(imports::end_paint(window, paint as usize)).is_some() as u32
}

/// PaintDesktop: the desktop's background painted into `dc` (the screen's DC for NULL); TRUE,
/// or FALSE for a memory DC (the last error untouched) or with 6 for a handle naming no DC.
#[unsafe(export_name = "f2k_export_PaintDesktop")]
pub extern "system" fn paint_desktop(dc: usize) -> u32 {
    let ours = dc == 0;
    let dc = if ours {
        let Some(screen) = answered(imports::get_dc(0)) else {
            return 0;
        };
        screen as usize
    } else {
        dc
    };
    let answer = imports::paint_desktop(dc);
    if ours {
        let _ = imports::delete_dc(dc);
    }
    // A DC handle is no window handle: its failure maps through the generic status mapping (6).
    failed_with(answer, imports::dos_error).unwrap_or(0)
}

/// A painting user32's own code makes of a window (the controls' WM_PAINT): BeginPaint over a
/// PAINTSTRUCT of its own, EndPaint when it drops.
pub struct Painting {
    window: usize,
    paint: PaintStruct,
}

impl Painting {
    /// The painting of `window` begun (its update region validated, a pending erase sent); none
    /// when BeginPaint answers no DC.
    pub fn begin(window: usize) -> Option<Painting> {
        let mut paint = PaintStruct::default();
        (begin(window, Some(Out::from(&mut paint))) != 0).then_some(Painting { window, paint })
    }

    /// The painting's DC, clipped to the update region.
    pub fn dc(&self) -> usize {
        self.paint.hdc as usize
    }

    /// The area to paint (rcPaint), in client coordinates.
    pub fn area(&self) -> Rect {
        self.paint.paint
    }
}

impl Drop for Painting {
    fn drop(&mut self) {
        let _ = imports::end_paint(self.window, &raw const self.paint as usize);
    }
}

/// The default window procedure's WM_PAINT: the window validated by painting nothing, BeginPaint
/// and EndPaint over a PAINTSTRUCT of its own.
pub fn validate_by_painting(window: usize) {
    let mut paint = PaintStruct::default();
    if begin(window, Some(Out::from(&mut paint))) != 0 {
        let _ = imports::end_paint(window, &raw const paint as usize);
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;

    use rtl::user::WM_PAINT;

    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::imports::host::{procedure, wm, LAST_ERROR};
    use crate::window::{create_window_ex_a, show_window, update_window};

    std::thread_local! {
        static PAINTS: RefCell<std::vec::Vec<PaintStruct>> = const { RefCell::new(std::vec::Vec::new()) };
        static ERASE_ANSWER: core::cell::Cell<i32> = const { core::cell::Cell::new(1) };
    }

    /// A procedure that paints as the guipaint fixture's does, and answers WM_ERASEBKGND as told.
    fn painter(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        match message {
            WM_PAINT => {
                let mut paint = PaintStruct::default();
                // SAFETY: the test's own PAINTSTRUCT.
                unsafe { begin_paint(window as usize, &mut paint) };
                end_paint(window as usize, &paint);
                PAINTS.with(|paints| paints.borrow_mut().push(paint));
                0
            }
            WM_ERASEBKGND => ERASE_ANSWER.with(|answer| answer.get()),
            _ => crate::message::def_window_proc_a(window as usize, message, wparam, lparam),
        }
    }

    fn window(visible: bool) -> usize {
        let class = WndClass {
            wnd_proc: procedure(painter) as usize,
            class_name: c"F2KGuipaint".as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the tests' own, and its name.
        let window = unsafe {
            register_class_a(&class);
            create_window_ex_a(
                0,
                c"F2KGuipaint".as_ptr().cast(),
                core::ptr::null(),
                0x8000_0000,
                0,
                0,
                320,
                200,
                0,
                0,
                0,
                0,
            )
        };
        if visible {
            show_window(window, 5);
        }
        window
    }

    /// A shown window's invalidation: GetUpdateRect reads the box, ValidateRect empties it; a
    /// hidden window has none.
    ///
    /// Pins: user32.InvalidateRect, user32.ValidateRect, user32.GetUpdateRect
    #[test]
    fn invalidation_and_validation() {
        let hidden = window(false);
        let mut rect = Rect::default();
        assert_eq!(invalidate_rect(hidden, core::ptr::null(), 1), 1);
        assert_eq!(get_update_rect(hidden, &mut rect, 0), 0);
        let shown = window(true);
        let sub = Rect {
            left: 10,
            top: 10,
            right: 50,
            bottom: 40,
        };
        assert_eq!(invalidate_rect(shown, &sub, 0), 1);
        assert_eq!(get_update_rect(shown, &mut rect, 0), 1);
        assert_eq!(rect, sub);
        assert_eq!(validate_rect(shown, core::ptr::null()), 1);
        assert_eq!(get_update_rect(shown, core::ptr::null_mut(), 0), 0);
        for answer in [
            invalidate_rect(0x7FFF_FFFC, core::ptr::null(), 1),
            get_update_rect(0x7FFF_FFFC, &mut rect, 0),
        ] {
            assert_eq!(answer, 0);
            assert_eq!(LAST_ERROR.with(|error| error.get()), 1400);
        }
    }

    /// UpdateWindow sends WM_PAINT once: BeginPaint's PAINTSTRUCT has the DC, rcPaint the client
    /// area, and fErase 0 after the procedure erased; a second UpdateWindow sends nothing.
    ///
    /// Pins: user32.UpdateWindow, user32.BeginPaint, user32.EndPaint
    #[test]
    fn update_window_paints_once() {
        let window = window(true);
        invalidate_rect(window, core::ptr::null(), 1);
        assert_eq!(update_window(window), 1);
        assert_eq!(update_window(window), 1);
        let paints = PAINTS.with(|paints| paints.take());
        assert_eq!(paints.len(), 1);
        assert_ne!(paints[0].hdc, 0);
        assert_eq!(paints[0].erase, 0);
        assert_eq!(
            paints[0].paint,
            Rect {
                left: 0,
                top: 0,
                right: 320,
                bottom: 200
            }
        );
        assert!(wm(|wm| wm.dcs.is_empty()), "EndPaint released the DC");
    }

    /// A procedure that leaves the erase undone leaves fErase set.
    ///
    /// Pins: user32.BeginPaint
    #[test]
    fn an_erase_left_undone_stays_pending() {
        let window = window(true);
        invalidate_rect(window, core::ptr::null(), 1);
        ERASE_ANSWER.with(|answer| answer.set(0));
        let mut paint = PaintStruct::default();
        // SAFETY: the test's own PAINTSTRUCT.
        assert_ne!(unsafe { begin_paint(window, &mut paint) }, 0);
        assert_eq!(paint.erase, 1);
        assert_eq!(end_paint(window, &paint), 1);
    }

    /// A bogus window is 1400 for BeginPaint, a null PAINTSTRUCT 998 for EndPaint.
    ///
    /// Pins: user32.BeginPaint, user32.EndPaint
    #[test]
    fn paint_errors() {
        let window = window(false);
        let mut paint = PaintStruct::default();
        // SAFETY: the test's own PAINTSTRUCT.
        assert_eq!(unsafe { begin_paint(0x7FFF_FFFC, &mut paint) }, 0);
        assert_eq!(LAST_ERROR.with(|error| error.get()), 1400);
        assert_eq!(end_paint(window, core::ptr::null()), 0);
        assert_eq!(LAST_ERROR.with(|error| error.get()), 998);
    }

    /// PaintDesktop: the desktop's background painted into a window's DC and into the screen's
    /// (NULL, made for the call and released again); a memory DC answers FALSE with the last
    /// error untouched; a handle naming no DC is FALSE with 6 (ERROR_INVALID_HANDLE, the
    /// generic status mapping — a DC handle is no window handle).
    ///
    /// Pins: user32.PaintDesktop
    #[test]
    fn paint_desktop_paints_the_windows_and_the_screens_dcs() {
        const UNSET: u32 = 0xF2F2_F2F2;
        let window = window(true);
        let dc = crate::dc::get_dc(window);
        assert_ne!(dc, 0);
        LAST_ERROR.with(|error| error.set(UNSET));
        assert_eq!(paint_desktop(dc), 1);
        assert_eq!(crate::dc::release_dc(window, dc), 1);

        LAST_ERROR.with(|error| error.set(UNSET));
        assert_eq!(paint_desktop(0), 1, "NULL: the screen's DC");
        assert!(wm(|wm| wm.dcs.is_empty()), "the screen DC released again");

        // SAFETY: no argument is read.
        let mem = unsafe { crate::imports::host::CreateCompatibleDC(0) };
        assert_ne!(mem, 0);
        LAST_ERROR.with(|error| error.set(UNSET));
        assert_eq!(paint_desktop(mem), 0);
        assert_eq!(
            LAST_ERROR.with(|error| error.get()),
            UNSET,
            "a memory DC fails with the error untouched"
        );
        // SAFETY: no pointers.
        assert_eq!(unsafe { crate::imports::host::DeleteDC(mem) }, 1);

        LAST_ERROR.with(|error| error.set(UNSET));
        assert_eq!(paint_desktop(0x7FFF_FFFC), 0);
        assert_eq!(LAST_ERROR.with(|error| error.get()), 6);
    }
}
