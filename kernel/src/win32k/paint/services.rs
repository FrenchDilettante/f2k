//! The painting services, user32's calls (see the module notes).

use rtl::user::{PaintStruct, HWND_LOCK_UPDATE_WINDOW};

use super::*;
use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::status::*;
use crate::win32k::queue::with_manager;
use crate::win32k::window::Session;
use crate::win32k::winsta::gui_thread;

/// The window a handle names; STATUS_INVALID_HANDLE for none.
fn window_of(windows: &Windows, handle: Handle) -> Result<WindowId, NtStatus> {
    windows
        .window_from_handle(handle.raw())
        .ok_or(STATUS_INVALID_HANDLE)
}

/// The rectangle a caller's pointer names; none for a null pointer.
fn read_rect(rect: UserAddr) -> Result<Option<Rect>, NtStatus> {
    if rect.is_null() {
        return Ok(None);
    }
    Ok(Some(rect.cast::<Rect>().read()?))
}

/// NtUserInvalidateRect(Window, Rect, Erase): see [`invalidate`] and [`invalidate_all`].
pub fn invalidate_rect(call: &mut NtCall, window: Handle, rect: UserAddr, erase: bool) -> NtResult {
    let caller = gui_thread(call)?.thread;
    let rect = read_rect(rect)?;
    with_manager(call.passive(), |m| {
        if window.raw() == 0 {
            invalidate_all(&mut m.windows, caller, erase);
            return Ok::<_, NtStatus>(());
        }
        let id = window_of(&m.windows, window)?;
        invalidate(&mut m.windows, id, rect, erase);
        Ok(())
    })?;
    Ok(STATUS_SUCCESS)
}

/// NtUserValidateRect(Window, Rect): see [`validate`]; a null window is
/// [`invalidate_all`]'s, as ValidateRect's documentation says.
pub fn validate_rect(call: &mut NtCall, window: Handle, rect: UserAddr) -> NtResult {
    let caller = gui_thread(call)?.thread;
    let rect = read_rect(rect)?;
    with_manager(call.passive(), |m| {
        if window.raw() == 0 {
            invalidate_all(&mut m.windows, caller, true);
            return Ok::<_, NtStatus>(());
        }
        let id = window_of(&m.windows, window)?;
        validate(&mut m.windows, id, rect);
        Ok(())
    })?;
    Ok(STATUS_SUCCESS)
}

/// The region a caller's handle names, copied; none for a null handle.
fn read_region(call: &mut NtCall, region: Handle) -> Result<Option<OwnedRegion>, NtStatus> {
    if region.raw() == 0 {
        return Ok(None);
    }
    crate::win32k::region::copy_of(call, region).map(Some)
}

/// NtUserInvalidateRgn(Window, Region, Erase): see [`invalidate_region`]; a null window is
/// [`invalidate_all`]'s, as InvalidateRect's.
pub fn invalidate_rgn(call: &mut NtCall, window: Handle, region: Handle, erase: bool) -> NtResult {
    let caller = gui_thread(call)?.thread;
    let region = read_region(call, region)?;
    with_manager(call.passive(), |m| {
        if window.raw() == 0 {
            invalidate_all(&mut m.windows, caller, erase);
            return Ok::<_, NtStatus>(());
        }
        let id = window_of(&m.windows, window)?;
        invalidate_region(
            &mut m.windows,
            id,
            region.as_ref().map(OwnedRegion::rects),
            erase,
        );
        Ok(())
    })?;
    Ok(STATUS_SUCCESS)
}

/// NtUserCallHwndParamLock's ValidateRgn(Window, Region): see [`validate_region`]; a null
/// window is
/// [`invalidate_all`]'s, as ValidateRect's.
pub fn validate_rgn(call: &mut NtCall, window: Handle, region: Handle) -> NtResult {
    let caller = gui_thread(call)?.thread;
    let region = read_region(call, region)?;
    with_manager(call.passive(), |m| {
        if window.raw() == 0 {
            invalidate_all(&mut m.windows, caller, true);
            return Ok::<_, NtStatus>(());
        }
        let id = window_of(&m.windows, window)?;
        validate_region(&mut m.windows, id, region.as_ref().map(OwnedRegion::rects));
        Ok(())
    })?;
    Ok(STATUS_SUCCESS)
}

/// NtUserGetUpdateRgn(Window, Region, Erase, Result): see [`update_region`]; the region
/// object made the copy, `Result` the region's complexity in its low half and [`UPDATE_ERASE`]
/// and [`UPDATE_FRAME`] in its high half.
pub fn get_update_rgn(
    call: &mut NtCall,
    window: Handle,
    region: Handle,
    erase: bool,
    result: UserPtr<u32>,
) -> NtResult {
    gui_thread(call)?;
    let (copy, bits) = with_manager(call.passive(), |m| {
        let id = window_of(&m.windows, window)?;
        update_region(&mut m.windows, id, erase).ok_or(STATUS_NO_MEMORY)
    })?;
    crate::win32k::region::assign(call, region, &copy)?;
    let complexity = copy.complexity() as u32 & 0xFFFF;
    result.write(complexity | ((bits & (UPDATE_ERASE | UPDATE_FRAME)) << 16))?;
    Ok(STATUS_SUCCESS)
}

/// NtUserGetUpdateRect(Window, Rect, Erase, Result): see [`update_rect`]; the rectangle
/// written when the pointer is not null.
pub fn get_update_rect(
    call: &mut NtCall,
    window: Handle,
    rect: UserAddr,
    erase: bool,
    result: UserPtr<u32>,
) -> NtResult {
    gui_thread(call)?;
    let (update, bits) = with_manager(call.passive(), |m| {
        let id = window_of(&m.windows, window)?;
        Ok::<_, NtStatus>(update_rect(&mut m.windows, id, erase))
    })?;
    if !rect.is_null() {
        rect.cast::<Rect>().write(update)?;
    }
    result.write(bits)?;
    Ok(STATUS_SUCCESS)
}

/// NtUserBeginPaint(Window, Paint): the PAINTSTRUCT, its DC clipped to the update region and
/// the window's visible region, its erase the pending one, its rcPaint the region's box, its
/// fRestore 1 when the frame is to be painted first (user32 sends WM_NCPAINT and clears it);
/// the window validated, the caller's caret taken off the screen when the paint covers it
/// ([`crate::win32k::caret`]). The DC is made before the window is validated, and closed again
/// when the PAINTSTRUCT cannot be written.
pub fn begin_paint(call: &mut NtCall, window: Handle, paint: UserAddr) -> NtResult {
    let caller = gui_thread(call)?.thread;
    let paint = paint.cast::<PaintStruct>();
    let area = with_manager(call.passive(), |m| {
        let id = window_of(&m.windows, window)?;
        Ok::<_, NtStatus>(paint_area(&m.windows, id))
    })?;
    let hdc = crate::win32k::dc::paint_dc(call, area.client, &area.update, &area.visible)?;
    with_manager(call.passive(), |m| {
        if let Some(id) = m.windows.window_from_handle(window.raw()) {
            begin_validate(&mut m.windows, id);
            crate::win32k::caret::paint_begins(&mut m.windows, caller, id);
        }
    });
    let written = paint.write(PaintStruct {
        hdc,
        erase: area.erase as i32,
        paint: area.paint,
        restore: area.frame as i32,
        ..PaintStruct::default()
    });
    if written.is_err() {
        let _ = crate::win32k::dc::release_paint_dc(call, hdc);
    }
    written?;
    Ok(STATUS_SUCCESS)
}

/// NtUserEndPaint(Window, Paint): the PAINTSTRUCT's DC released (a DC already gone is no
/// failure: EndPaint always succeeds once its arguments are read), the caller's caret put
/// back on the screen when BeginPaint took it off.
pub fn end_paint(call: &mut NtCall, window: Handle, paint: UserAddr) -> NtResult {
    let caller = gui_thread(call)?.thread;
    with_manager(call.passive(), |m| {
        window_of(&m.windows, window)?;
        crate::win32k::caret::paint_ends(&mut m.windows, caller);
        Ok::<_, NtStatus>(())
    })?;
    let paint = paint.cast::<PaintStruct>().read()?;
    let _ = crate::win32k::dc::release_paint_dc(call, paint.hdc);
    Ok(STATUS_SUCCESS)
}

/// NtUserRedrawWindow(Window, Rect, Region, Flags): see [`redraw`] (the rectangle, client
/// coordinates, when given; the region otherwise; the client area for neither), then, with
/// RDW_UPDATENOW, [`update_window`] (the window alone with RDW_NOCHILDREN). A null window is
/// the caller's desktop window. RDW_ERASENOW's erase is user32's.
pub fn redraw_window(
    call: &mut NtCall,
    window: Handle,
    rect: UserAddr,
    region: Handle,
    flags: u32,
) -> NtResult {
    let caller = gui_thread(call)?.thread;
    let rect = read_rect(rect)?;
    let region = match rect {
        Some(_) => None,
        None => read_region(call, region)?,
    };
    crate::win32k::queue::with_session(call.passive(), |s| {
        let id = if window.raw() == 0 {
            s.windows()
                .thread_desktop_window(caller)
                .ok_or(STATUS_INVALID_HANDLE)?
        } else {
            window_of(s.windows(), window)?
        };
        let rects = match (&rect, &region) {
            (Some(rect), _) => Some(rect_rects(rect)),
            (None, Some(region)) => Some(region.rects()),
            (None, None) => None,
        };
        redraw(s.windows(), id, rects, flags);
        if flags & RDW_UPDATENOW != 0 {
            update_window(s, id, flags & RDW_NOCHILDREN == 0);
        }
        Ok::<_, NtStatus>(())
    })?;
    Ok(STATUS_SUCCESS)
}

/// NtUserCallHwndLock(Window, Routine): UpdateWindow ([`update_window`]), and the focus and
/// activation routines ([`crate::win32k::focus::call_hwnd_lock`]); STATUS_INVALID_PARAMETER
/// for another routine.
pub fn call_hwnd_lock(call: &mut NtCall, window: Handle, routine: u32) -> NtResult {
    let caller = gui_thread(call)?.thread;
    crate::win32k::queue::with_session(call.passive(), |s| {
        let id = window_of(s.windows(), window)?;
        match routine {
            HWND_LOCK_UPDATE_WINDOW => {
                update_window(s, id, true);
                Ok(())
            }
            _ => crate::win32k::focus::call_hwnd_lock(s, caller, id, routine)
                .unwrap_or(Err(STATUS_INVALID_PARAMETER)),
        }
    })?;
    Ok(STATUS_SUCCESS)
}
