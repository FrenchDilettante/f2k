//! win32k's focus, activation, caret and keyboard input services.

use rtl::gdi::Rect;
use rtl::status::{checked, written, NtStatus};
use rtl::user::{CursorInfo, GuiThreadInfo, MouseMovePoint, Msg, Point, TrackMouseEvent};

use super::{raw, UserBuffer};

// --- win32k: the focus and activation

/// NtUserSetFocus: the focus to `window` (0: to no window); the window that had it (0 for none, or
/// for a refusal).
pub fn set_focus(window: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    written(|previous| unsafe { raw::NtUserSetFocus(window, previous) })
}

/// NtUserSetActiveWindow: `window` activated; the window that was active (0 for none, or for a
/// refusal).
pub fn set_active_window(window: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    written(|previous| unsafe { raw::NtUserSetActiveWindow(window, previous) })
}

/// NtUserGetForegroundWindow: the foreground window (0 for none).
pub fn foreground_window() -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    written(|window| unsafe { raw::NtUserGetForegroundWindow(window) })
}

/// NtUserSetCapture: the mouse capture to `window` (0: released); the window that had it (0 for
/// none, or for a refusal).
pub fn set_capture(window: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    written(|previous| unsafe { raw::NtUserSetCapture(window, previous) })
}

/// NtUserSetCursor: the cursor's shape set to `cursor`; the one it replaces.
pub fn set_cursor(cursor: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    written(|previous| unsafe { raw::NtUserSetCursor(cursor, previous) })
}

/// NtUserClipCursor: the cursor kept in `rect` (none: freed).
pub fn clip_cursor(rect: Option<&Rect>) -> Result<(), NtStatus> {
    let rect = rect.map_or(core::ptr::null(), core::ptr::from_ref);
    // SAFETY: the kernel reads the local rectangle, if any.
    checked(unsafe { raw::NtUserClipCursor(rect) })
}

/// NtUserGetClipCursor: the rectangle the cursor is kept in.
pub fn get_clip_cursor() -> Result<Rect, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|rect| unsafe { raw::NtUserGetClipCursor(rect) })
}

/// NtUserGetCursorInfo: the cursor's flags, handle and place, after `info`'s size.
pub fn get_cursor_info(info: &mut CursorInfo) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads and writes the local structure.
    checked(unsafe { raw::NtUserGetCursorInfo(info) })
}

/// NtUserTrackMouseEvent: TrackMouseEvent of `tme`, TME_QUERY's answer written back into it.
pub fn track_mouse_event(tme: &mut TrackMouseEvent) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads and writes the local structure.
    checked(unsafe { raw::NtUserTrackMouseEvent(tme) })
}

/// NtUserGetMouseMovePointsEx: the mouse's kept moves from `point` into `points`, in
/// `resolution`'s points, each `size` bytes as the caller says; how many were written.
pub fn get_mouse_move_points(
    size: u32,
    point: &MouseMovePoint,
    points: &mut [MouseMovePoint],
    resolution: u32,
) -> Result<u32, NtStatus> {
    let (at, count) = (points.as_mut_ptr(), points.len() as u32);
    // SAFETY: the kernel reads the local point and writes at most `count` points into the slice.
    written(|n| unsafe { raw::NtUserGetMouseMovePointsEx(size, point, at, count, resolution, n) })
}

/// NtUserGetThreadState: the routine `routine` (rtl::user's THREAD_STATE_*): its result.
pub fn thread_state(routine: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the result into the local.
    written(|result| unsafe { raw::NtUserGetThreadState(routine, result) })
}

// --- win32k: the caret

/// NtUserCreateCaret: a caret of `window`, gray or solid, `width` by `height`; whether it was made.
pub fn create_caret(window: usize, gray: bool, width: i32, height: i32) -> Result<bool, NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    written(|made| unsafe { raw::NtUserCreateCaret(window, gray as u32, width, height, made) })
        .map(|made| made != 0)
}

/// NtUserShowCaret (`show`) or NtUserHideCaret: the caret of `window` (0: whatever window it is
/// in) shown or hidden once more; whether it was.
pub fn show_caret(window: usize, show: bool) -> Result<bool, NtStatus> {
    let call = if show {
        raw::NtUserShowCaret
    } else {
        raw::NtUserHideCaret
    };
    // SAFETY: the kernel writes the answer into the local.
    written(|done| unsafe { call(window, done) }).map(|done: u32| done != 0)
}

/// NtUserGetCaretPos: the calling thread's caret place.
pub fn caret_pos() -> Result<Point, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|point| unsafe { raw::NtUserGetCaretPos(point) })
}

/// NtUserGetGUIThreadInfo: the GUITHREADINFO of the thread `thread` (its id; 0 for the foreground
/// thread).
pub fn gui_thread_info(thread: u32) -> Result<GuiThreadInfo, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|info| unsafe { raw::NtUserGetGUIThreadInfo(thread, info) })
}

/// NtUserCallTwoParam: the routine `routine` (rtl::user's TWO_PARAM_*) with its two parameters: its
/// result.
pub fn call_two_param(param1: u32, param2: u32, routine: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the result into the local.
    written(|result| unsafe { raw::NtUserCallTwoParam(param1, param2, routine, result) })
}

/// NtUserCallHwndParamLock: the routine `routine` (rtl::user's HWND_PARAM_LOCK_*) on `window` with
/// `param`: its result.
pub fn call_hwnd_param_lock(window: usize, param: u32, routine: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the result into the local.
    written(|result| unsafe { raw::NtUserCallHwndParamLock(window, param, routine, result) })
}

// --- win32k: the keyboard input

/// NtUserSendInput: the `count` INPUT records of `size` bytes each at `inputs` (the caller's,
/// read by the kernel) run; how many ran.
pub fn send_input(count: u32, inputs: usize, size: i32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the records through its fault-tolerant copies, and writes the
    // local.
    written(|sent| unsafe { raw::NtUserSendInput(count, inputs, size, sent) })
}

/// NtUserGetKeyState: the calling thread's state of the key `vk`, as GetKeyState answers it.
pub fn get_key_state(vk: i32) -> Result<u16, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|state| unsafe { raw::NtUserGetKeyState(vk, state) }).map(|state| state as u16)
}

/// NtUserGetAsyncKeyState: the system's state of the key `vk`, as GetAsyncKeyState answers it.
pub fn get_async_key_state(vk: i32) -> Result<u16, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|state| unsafe { raw::NtUserGetAsyncKeyState(vk, state) }).map(|state| state as u16)
}

/// NtUserGetKeyboardState: the calling thread's key state into the caller's 256 bytes.
pub fn get_keyboard_state(keys: UserBuffer<'_>) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the caller's buffer through its fault-tolerant copies.
    checked(unsafe { raw::NtUserGetKeyboardState(keys.address()) })
}

/// NtUserSetKeyboardState: the calling thread's key state from the caller's 256 bytes at `keys`.
pub fn set_keyboard_state(keys: usize) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the caller's array through its fault-tolerant copies.
    checked(unsafe { raw::NtUserSetKeyboardState(keys) })
}

/// NtUserTranslateMessage: the character `msg`'s key makes posted for its window; whether one
/// was.
pub fn translate_message(msg: &Msg) -> Result<bool, NtStatus> {
    // SAFETY: the kernel reads the local MSG and writes the local answer.
    written(|translated| unsafe { raw::NtUserTranslateMessage(msg, 0, translated) })
        .map(|translated| translated != 0)
}
