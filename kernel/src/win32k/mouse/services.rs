//! The mouse's and the cursor's services, user32's calls (F2K's argument lists, see
//! [`crate::win32k`]; Windows 2000's numbers):
//!
//! - NtUserSetCursor (0x11EC)(handle Cursor, ptr<u32> Previous): the caller's queue's cursor set
//!   ([`super::set_cursor`]), the one it replaces into `Previous`;
//! - NtUserClipCursor (0x1140)(ptr Rect): the cursor kept in the RECT at `Rect`, none for 0
//!   ([`super::settings::clip_cursor`]);
//! - NtUserGetClipCursor (0x117F)(ptr Rect): the clip's rectangle into the RECT at `Rect`, the
//!   screen's with none;
//! - NtUserGetCursorInfo (0x1185)(ptr Info): CURSORINFO's flags, cursor and place
//!   ([`super::cursor_info`]) written after its size, which user32 checked;
//! - NtUserTrackMouseEvent (0x1221)(ptr Tme): TrackMouseEvent ([`super::track`]), TME_QUERY's
//!   answer written back;
//! - NtUserGetMouseMovePointsEx (0x119B)(u32 Size, ptr Point, ptr Points, u32 Count, u32
//!   Resolution, ptr<u32> Written): the kept moves ([`super::history`]) into the caller's `Count`
//!   MOUSEMOVEPOINTs, how many were written into `Written`.
//!
//! GetCursorPos, GetCursor and GetCapture are NtUserGetThreadState's routines, SetCapture and
//! ReleaseCapture [`crate::win32k::focus`]'s, SetCursorPos NtUserCallTwoParam's
//! ([`crate::win32k::caret`]'s service); GetDoubleClickTime, SetDoubleClickTime and
//! SwapMouseButton are NtUserCallNoParam's and NtUserCallOneParam's routines, SM_SWAPBUTTON
//! ONE_PARAM_GET_SYSTEM_METRICS's.

#[cfg(target_arch = "x86")]
mod target {
    use rtl::gdi::Rect;
    use rtl::user::{CursorInfo, MouseMovePoint, TrackMouseEvent, MOUSE_MOVE_POINTS, TME_QUERY};

    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::status::*;
    use crate::win32k::queue::{cursor_level_start, millis, now, with_manager};
    use crate::win32k::winsta::gui_thread;

    /// NtUserSetCursor(Cursor, Previous): the caller's queue's cursor set to the cursor `cursor`
    /// names (0 for none), the pointer drawn with it as the session ends; the cursor it replaces
    /// into `previous`.
    pub fn set_cursor(call: &mut NtCall, cursor: Handle, previous: UserPtr<u32>) -> NtResult {
        let caller = gui_thread(call)?.thread;
        let had = with_manager(call.passive(), |m| {
            super::super::set_cursor(&mut m.windows, &m.classes, caller, cursor.raw())
        })?;
        previous.write(had)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserClipCursor(Rect): the cursor kept in the rectangle at `rect` (none for 0).
    pub fn clip_cursor(call: &mut NtCall, rect: UserAddr) -> NtResult {
        gui_thread(call)?;
        let rect = match rect.is_null() {
            true => None,
            false => Some(rect.cast::<Rect>().read()?),
        };
        let screen = crate::win32k::display::screen_rect();
        with_manager(call.passive(), |m| {
            super::super::settings::clip_cursor(&mut m.windows, rect, screen)
        })?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserGetClipCursor(Rect): the rectangle the cursor is kept in into `rect`.
    pub fn get_clip_cursor(call: &mut NtCall, rect: UserAddr) -> NtResult {
        gui_thread(call)?;
        let screen = crate::win32k::display::screen_rect();
        let clip = with_manager(call.passive(), |m| {
            m.windows.input.cursor.settings.clip_rect(screen)
        });
        rect.cast::<Rect>().write(clip)?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserGetCursorInfo(Info): the cursor's flags, handle and place into the CURSORINFO at
    /// `info`, its size as the caller set it.
    pub fn get_cursor_info(call: &mut NtCall, info: UserAddr) -> NtResult {
        gui_thread(call)?;
        let at = info.cast::<CursorInfo>();
        let asked = at.read()?;
        let screen = crate::win32k::display::screen_rect();
        let answer = with_manager(call.passive(), |m| {
            super::super::cursor_info(&m.windows, screen, cursor_level_start())
        });
        at.write(CursorInfo {
            cb_size: asked.cb_size,
            ..answer
        })?;
        Ok(STATUS_SUCCESS)
    }

    /// NtUserTrackMouseEvent(Tme): TrackMouseEvent with the TRACKMOUSEEVENT at `tme`; TME_QUERY's
    /// answer written back into it.
    pub fn track_mouse_event(call: &mut NtCall, tme: UserAddr) -> NtResult {
        let caller = gui_thread(call)?.thread;
        let at = tme.cast::<TrackMouseEvent>();
        let mut asked = at.read()?;
        let query = asked.flags & TME_QUERY != 0;
        let screen = crate::win32k::display::screen_rect();
        let time = millis(now());
        with_manager(call.passive(), |m| {
            super::super::track::track_mouse_event(&mut m.windows, caller, &mut asked, screen, time)
        })?;
        if query {
            at.write(asked)?;
        }
        Ok(STATUS_SUCCESS)
    }

    /// NtUserGetMouseMovePointsEx(Size, Point, Points, Count, Resolution, Written): the kept moves
    /// from the MOUSEMOVEPOINT at `point` into the `count` at `points`; how many into `written`.
    pub fn get_mouse_move_points(
        call: &mut NtCall,
        size: u32,
        point: UserAddr,
        points: UserAddr,
        count: u32,
        resolution: u32,
        written: UserPtr<u32>,
    ) -> NtResult {
        gui_thread(call)?;
        if count as usize > MOUSE_MOVE_POINTS {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let from = point.cast::<MouseMovePoint>().read()?;
        let mut out = [MouseMovePoint::default(); MOUSE_MOVE_POINTS];
        let out = &mut out[..count as usize];
        let screen = crate::win32k::display::screen_rect();
        let found = with_manager(call.passive(), |m| {
            let history = &m.windows.input.cursor.history;
            history.points(size, &from, out, resolution, screen)
        })?;
        let each = core::mem::size_of::<MouseMovePoint>() as u32;
        for (index, point) in out.iter().take(found).enumerate() {
            let at = points.offset(index as u32 * each);
            at.cast::<MouseMovePoint>().write(*point)?;
        }
        written.write(found as u32)?;
        Ok(STATUS_SUCCESS)
    }
}

#[cfg(target_arch = "x86")]
pub use target::*;

// The host builds have no processes and no user memory: the services answer nothing (the host
// tests drive the state itself).
#[cfg(not(target_arch = "x86"))]
mod host {
    use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
    use crate::status::*;

    pub fn set_cursor(_: &mut NtCall, _: Handle, _: UserPtr<u32>) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn clip_cursor(_: &mut NtCall, _: UserAddr) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn get_clip_cursor(_: &mut NtCall, _: UserAddr) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn get_cursor_info(_: &mut NtCall, _: UserAddr) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn track_mouse_event(_: &mut NtCall, _: UserAddr) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }

    pub fn get_mouse_move_points(
        _: &mut NtCall,
        _: u32,
        _: UserAddr,
        _: UserAddr,
        _: u32,
        _: u32,
        _: UserPtr<u32>,
    ) -> NtResult {
        Err(STATUS_NOT_IMPLEMENTED)
    }
}

#[cfg(not(target_arch = "x86"))]
pub use host::*;
