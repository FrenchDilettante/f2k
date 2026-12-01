//! The stand-ins' cursor services: the clip, the cursor's information, TrackMouseEvent's calls
//! and the kept mouse moves.

use std::cell::{Cell, RefCell};
use std::vec::Vec;

use rtl::gdi::Rect;
use rtl::status::*;
use rtl::user::*;

use super::*;

std::thread_local! {
    /// The clip (none: the screen), the TRACKMOUSEEVENTs NtUserTrackMouseEvent was given, and the
    /// moves NtUserGetMouseMovePointsEx answers, newest first.
    pub static CLIP: Cell<Option<Rect>> = const { Cell::new(None) };
    pub static TRACKED: RefCell<Vec<TrackMouseEvent>> = const { RefCell::new(Vec::new()) };
    pub static MOVES: RefCell<Vec<MouseMovePoint>> = const { RefCell::new(Vec::new()) };
}

pub unsafe extern "system" fn NtUserClipCursor(rect: *const Rect) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    // SAFETY: the caller's rectangle, if any.
    let rect = (!rect.is_null()).then(|| unsafe { rect.read() });
    CLIP.with(|clip| clip.set(rect));
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserGetClipCursor(rect: *mut Rect) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let clip = CLIP.with(Cell::get).unwrap_or(SCREEN);
    // SAFETY: the caller's out-pointer.
    unsafe { rect.write(clip) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserGetCursorInfo(info: *mut CursorInfo) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    let (cursor, at, level) = wm(|wm| (wm.cursor, wm.cursor_pos, wm.cursor_level));
    // SAFETY: the caller's structure.
    let size = unsafe { info.read() }.cb_size;
    let answer = CursorInfo {
        cb_size: size,
        flags: u32::from(level >= 0),
        cursor,
        pt: Point {
            x: i32::from(at as u16 as i16),
            y: i32::from((at >> 16) as u16 as i16),
        },
    };
    // SAFETY: the caller's structure.
    unsafe { info.write(answer) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserTrackMouseEvent(tme: *mut TrackMouseEvent) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    // SAFETY: the caller's structure.
    let asked = unsafe { tme.read() };
    TRACKED.with(|tracked| tracked.borrow_mut().push(asked));
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserGetMouseMovePointsEx(
    _size: u32,
    point: *const MouseMovePoint,
    points: *mut MouseMovePoint,
    count: u32,
    _resolution: u32,
    written: *mut u32,
) -> u32 {
    SERVICES.with(|services| services.set(services.get() + 1));
    // SAFETY: the caller's point.
    let from = unsafe { point.read() };
    let moves = MOVES.with(|moves| moves.borrow().clone());
    let Some(first) = moves.iter().position(|p| p.x == from.x && p.y == from.y) else {
        return NtStatus::from_win32(rtl::winerror::ERROR_POINT_NOT_FOUND).0;
    };
    let mut n = 0;
    for (index, point) in moves[first..].iter().take(count as usize).enumerate() {
        // SAFETY: the caller's buffer of `count` points.
        unsafe { points.add(index).write(*point) };
        n += 1;
    }
    // SAFETY: the caller's out-pointer.
    unsafe { written.write(n) };
    STATUS_SUCCESS
}
