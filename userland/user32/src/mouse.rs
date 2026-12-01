//! The mouse: the capture (SetCapture, GetCapture, ReleaseCapture), the cursor's place and shape
//! (GetCursorPos, SetCursorPos, SetCursor, GetCursor, ShowCursor), the mouse's settings
//! (GetDoubleClickTime, SetDoubleClickTime, SwapMouseButton), mouse_event, TrackMouseEvent and
//! GetMouseMovePointsEx, each over its win32k service ([`imports`]); DragDetect's loop
//! ([`drag_detect`]); and the default window procedure's mouse messages (WM_SETCURSOR,
//! WM_MOUSEACTIVATE, WM_MOUSEWHEEL, WM_CANCELMODE's release of the capture).
//!
//! The mouse's events reach the windows through win32k ([`crate::keyboard`]'s SendInput, and
//! mouse_event, which is SendInput's MOUSEINPUT), which posts the mouse messages, asks the window
//! where the point is (WM_NCHITTEST) as the thread reads them, and sends WM_MOUSEACTIVATE and
//! WM_SETCURSOR before the thread has them, as Windows 2000's queue does. win32k draws the cursor
//! (its pointer): the cursor SetCursor set on the thread of the queue the cursor is over (each
//! queue keeps its own, the hourglass at first), at the cursor's place, while that queue's display
//! count is 0 or more.

use rtl::nonclient::{
    HTBOTTOM,
    HTBOTTOMLEFT,
    HTBOTTOMRIGHT,
    HTCLIENT,
    HTERROR,
    HTLEFT,
    HTRIGHT,
    HTTOP,
    HTTOPLEFT,
    HTTOPRIGHT,
};
use rtl::user::*;
use rtl::window::GCL_HCURSOR;

use crate::{
    answered,
    class,
    failed,
    failed_with,
    imports,
    message,
    window,
    Out,
    ERROR_INVALID_PARAMETER,
};

/// The stock cursors the default procedure sets (winuser.h's IDC_* ids).
const IDC_ARROW: u16 = 32512;
const IDC_SIZENWSE: u16 = 32642;
const IDC_SIZENESW: u16 = 32643;
const IDC_SIZEWE: u16 = 32644;
const IDC_SIZENS: u16 = 32645;
const IDC_SIZEALL: u16 = 32646;

// --- The capture ---------------------------------------------------------------------------------

/// SetCapture: the mouse's messages all to `window`, a window of the calling thread's, wherever
/// the cursor is; the window that had the capture (NULL for none). The window that loses it is
/// sent WM_CAPTURECHANGED, lParam `window`, before the call returns (the mousein capture). NULL for
/// another thread's window; NULL with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_SetCapture")]
pub extern "system" fn set_capture(window: usize) -> usize {
    answered(imports::set_capture(window)).unwrap_or(0) as usize
}

/// GetCapture: the calling thread's capture window, NULL for none.
#[unsafe(export_name = "f2k_export_GetCapture")]
pub extern "system" fn get_capture() -> usize {
    imports::thread_state(THREAD_STATE_CAPTURE_WINDOW).unwrap_or(0) as usize
}

/// ReleaseCapture: the calling thread's capture taken from its window, which is sent
/// WM_CAPTURECHANGED, lParam NULL; TRUE, with the capture or without (the mousein capture).
#[unsafe(export_name = "f2k_export_ReleaseCapture")]
pub extern "system" fn release_capture() -> u32 {
    answered(imports::call_no_param(NO_PARAM_RELEASE_CAPTURE)).is_some() as u32
}

// --- The cursor ----------------------------------------------------------------------------------

/// GetCursorPos: the cursor's place on the screen into the caller's POINT; TRUE.
///
/// # Safety
///
/// The caller's POINT, as for the platform's.
#[unsafe(export_name = "f2k_export_GetCursorPos")]
pub unsafe extern "system" fn get_cursor_pos(point: *mut Point) -> u32 {
    let Some(at) = answered(imports::thread_state(THREAD_STATE_CURSOR_POS)) else {
        return 0;
    };
    let place = Point {
        x: i32::from(at as u16 as i16),
        y: i32::from((at >> 16) as u16 as i16),
    };
    // SAFETY: the caller's POINT.
    unsafe { Out::new(point) }.set(place);
    1
}

/// SetCursorPos: the cursor to the screen point (`x`, `y`), kept on the screen, and the window
/// under it sent a mouse move as for any of the mouse's (only the mouse's own events count as its
/// moves: the next one to this place still posts one); TRUE.
#[unsafe(export_name = "f2k_export_SetCursorPos")]
pub extern "system" fn set_cursor_pos(x: i32, y: i32) -> u32 {
    answered(imports::call_two_param(
        x as u32,
        y as u32,
        TWO_PARAM_SET_CURSOR_POS,
    ))
    .is_some() as u32
}

/// SetCursor: the calling thread's queue's cursor (NULL for none), drawn at once where the cursor
/// is when the cursor is over the thread's windows; the cursor it replaces (the hourglass at the
/// queue's start). NULL with ERROR_INVALID_CURSOR_HANDLE for a handle naming no cursor, the
/// cursor left as it was (the cursor capture's destroyed cursor).
#[unsafe(export_name = "f2k_export_SetCursor")]
pub extern "system" fn set_cursor(cursor: usize) -> usize {
    answered(imports::set_cursor(cursor)).unwrap_or(0) as usize
}

/// ShowCursor: the calling thread's display count one up (`show`) or one down, the new count
/// answered; the cursor shows over the thread's windows while it is 0 or more. The count starts at
/// 0 when the system has a mouse and at -1 without one (SM_MOUSEPRESENT 0), as Windows 2000's.
#[unsafe(export_name = "f2k_export_ShowCursor")]
pub extern "system" fn show_cursor(show: u32) -> i32 {
    imports::call_one_param((show != 0) as u32, ONE_PARAM_SHOW_CURSOR).unwrap_or(0) as i32
}

/// GetCursor: the calling thread's queue's cursor, as SetCursor set it.
#[unsafe(export_name = "f2k_export_GetCursor")]
pub extern "system" fn get_cursor() -> usize {
    imports::thread_state(THREAD_STATE_CURSOR).unwrap_or(0) as usize
}

// --- The mouse's settings ------------------------------------------------------------------------

/// GetDoubleClickTime: the system's double-click time, in milliseconds (500 by default): the one
/// time win32k's double-clicks, the menu loop and the system menu's double-click go by.
#[unsafe(export_name = "f2k_export_GetDoubleClickTime")]
pub extern "system" fn get_double_click_time() -> u32 {
    imports::call_one_param(0, ONE_PARAM_GET_DOUBLE_CLICK_TIME).unwrap_or(500)
}

/// SetDoubleClickTime: the system's double-click time set to `ms` (0 for the default, 500; at
/// most 5,000, as the cursor capture shows); TRUE.
#[unsafe(export_name = "f2k_export_SetDoubleClickTime")]
pub extern "system" fn set_double_click_time(ms: u32) -> u32 {
    answered(imports::call_one_param(ms, ONE_PARAM_SET_DOUBLE_CLICK_TIME)).is_some() as u32
}

/// SwapMouseButton: the left and right buttons swapped (`swap`) or not, for every mouse event
/// after, SendInput's and the mouse's (SM_SWAPBUTTON answers it); whether they were swapped before.
#[unsafe(export_name = "f2k_export_SwapMouseButton")]
pub extern "system" fn swap_mouse_button(swap: u32) -> u32 {
    imports::call_one_param((swap != 0) as u32, ONE_PARAM_SWAP_MOUSE_BUTTON).unwrap_or(0)
}

/// mouse_event: one mouse event, as SendInput runs a MOUSEINPUT of these fields (the move's
/// amounts signed for a relative move).
#[unsafe(export_name = "f2k_export_mouse_event")]
pub extern "system" fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra_info: u32) {
    let input = Input::of_mouse(&MouseInput {
        dx: dx as i32,
        dy: dy as i32,
        data,
        flags,
        time: 0,
        extra_info,
    });
    let size = core::mem::size_of::<Input>() as i32;
    let _ = imports::send_input(1, &raw const input as usize, size);
}

/// TrackMouseEvent: WM_MOUSELEAVE and WM_MOUSEHOVER tracked for a window, a tracking cancelled or
/// asked about (TME_QUERY's answer written back), as win32k tracks them
/// (kernel/src/win32k/mouse/track.rs); FALSE with ERROR_INVALID_PARAMETER unless the structure's
/// cbSize is TRACKMOUSEEVENT's 16, with ERROR_INVALID_WINDOW_HANDLE for a handle naming no window,
/// with ERROR_INVALID_FLAGS for a flag it does not know.
///
/// # Safety
///
/// The caller's TRACKMOUSEEVENT, as for the platform's.
#[unsafe(export_name = "f2k_export_TrackMouseEvent")]
pub unsafe extern "system" fn track_mouse_event(tme: *mut TrackMouseEvent) -> u32 {
    if tme.is_null() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    // SAFETY: the caller's structure.
    let mut out = unsafe { Out::new(tme) };
    let mut asked = out.get();
    if asked.cb_size as usize != core::mem::size_of::<TrackMouseEvent>() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    if answered(imports::track_mouse_event(&mut asked)).is_none() {
        return 0;
    }
    out.set(asked);
    1
}

/// GetMouseMovePointsEx: the mouse's last moves from the one at the caller's point (its time too,
/// when not 0), newest first, into the caller's `count` points, in screen points or the mouse's
/// 0-65535 (GMMP_USE_HIGH_RESOLUTION_POINTS); how many, or -1 with the last error:
/// ERROR_POINT_NOT_FOUND for a place no move went to, ERROR_INVALID_PARAMETER for a size other than
/// MOUSEMOVEPOINT's or more than 64 points (kernel/src/win32k/mouse/history.rs).
///
/// # Safety
///
/// The caller's point and its `count` points, as for the platform's.
#[unsafe(export_name = "f2k_export_GetMouseMovePointsEx")]
pub unsafe extern "system" fn get_mouse_move_points_ex(
    size: u32,
    point: *const MouseMovePoint,
    points: *mut MouseMovePoint,
    count: i32,
    resolution: u32,
) -> i32 {
    if size as usize != core::mem::size_of::<MouseMovePoint>()
        || !(0..=MOUSE_MOVE_POINTS as i32).contains(&count)
        || point.is_null()
        || points.is_null()
    {
        failed::<()>(ERROR_INVALID_PARAMETER);
        return -1;
    }
    // SAFETY: the caller's point.
    let from = unsafe { rtl::edge::In::new(point) }.read();
    let mut kept = [MouseMovePoint::default(); MOUSE_MOVE_POINTS];
    let kept = &mut kept[..count as usize];
    let answer = imports::get_mouse_move_points(size, &from, kept, resolution);
    let Some(found) = failed_with(answer, imports::dos_error) else {
        return -1;
    };
    // SAFETY: the caller's `count` points, of which `found` are written.
    let mut out = unsafe { rtl::edge::OutBuf::new(points, count as usize) };
    out.put(&kept[..found as usize]);
    found as i32
}

// --- DragDetect ----------------------------------------------------------------------------------

/// DragDetect: whether the mouse drags from the screen point (`x`, `y`), the left button down, as
/// Windows 2000's xxxDragDetect watches it: FALSE at once when the button is not down (the
/// thread's key state); otherwise `window` takes the capture and the thread's mouse messages are
/// read (and dropped) until a move leaves the drag rectangle (SM_CXDRAG by SM_CYDRAG on each side
/// of the point: TRUE), the button goes up (FALSE) or Escape is pressed (FALSE); the capture is
/// released after (the cursor capture's drag section).
#[unsafe(export_name = "f2k_export_DragDetect")]
pub extern "system" fn drag_detect(window: usize, x: i32, y: i32) -> u32 {
    if imports::get_key_state(VK_LBUTTON as i32).unwrap_or(0) & 0x8000 == 0 {
        return 0;
    }
    let (dx, dy) = (
        crate::display::system_metric(rtl::display::SM_CXDRAG),
        crate::display::system_metric(rtl::display::SM_CYDRAG),
    );
    let rect = rtl::gdi::Rect::new(x - dx, y - dy, x + dx, y + dy);
    set_capture(window);
    let dragged = loop {
        let mut receipt = Receipt::default();
        let taken = imports::peek_message(&mut receipt, 0, WM_MOUSEFIRST, WM_MOUSELAST, PM_REMOVE);
        if taken.is_ok() && receipt.kind != RECEIVED_NONE {
            let msg = receipt.msg;
            match msg.message {
                WM_LBUTTONUP => break false,
                WM_MOUSEMOVE if !rect.contains(msg.pt.x, msg.pt.y) => break true,
                _ => continue,
            }
        }
        let taken = imports::peek_message(&mut receipt, 0, WM_KEYFIRST, WM_KEYLAST, PM_REMOVE);
        if taken.is_ok() && receipt.kind != RECEIVED_NONE {
            if receipt.msg.message == WM_KEYDOWN && receipt.msg.wparam == VK_ESCAPE {
                break false;
            }
            continue;
        }
        if get_capture() != window {
            break false;
        }
        message::wait_message();
    };
    release_capture();
    dragged as u32
}

// --- The default procedure's messages ------------------------------------------------------------

/// The window's parent, when it is a child window.
fn child_parent(window: usize) -> Option<usize> {
    if window::style_of(window).unwrap_or(0) & WS_CHILD == 0 {
        return None;
    }
    window::links(window)
        .ok()
        .map(|links| links.parent as usize)
        .filter(|&parent| parent != 0)
}

/// The stock cursor `id`.
fn stock(id: u16) -> usize {
    crate::cursor::stock(id, rtl::icon::RT_CURSOR)
}

/// DefWindowProc's WM_SETCURSOR, as Windows 2000's: a child asks its parent first, and stops when
/// the parent answers TRUE; a press on HTERROR (a disabled window's, lParam's high word a button's
/// press) beeps (MessageBeep(0)); then the cursor the hit-test code (lParam's low word) calls for
/// is set: the class's cursor in the client area (none set for a class without one), a sizing
/// border's arrows on the borders, the arrow elsewhere. FALSE: the window's children may set their
/// own.
pub fn set_cursor_default(window: usize, wparam: u32, lparam: i32) -> i32 {
    if let Some(parent) = child_parent(window) {
        if message::send(parent, WM_SETCURSOR, wparam, lparam).unwrap_or(0) != 0 {
            return 1;
        }
    }
    let message = lparam as u32 >> 16;
    if lparam as u32 & 0xFFFF == HTERROR as u16 as u32
        && matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN)
    {
        crate::sound::message_beep(0);
    }
    let cursor = match lparam as u32 & 0xFFFF {
        HTCLIENT => class::get_class_long_w(window, GCL_HCURSOR) as usize,
        hit => cursor_for(hit),
    };
    if cursor != 0 {
        set_cursor(cursor);
    }
    0
}

/// The stock cursor of the non-client hit-test code `hit`: a sizing border's arrows on the
/// borders, the arrow elsewhere.
pub fn cursor_for(hit: u32) -> usize {
    match hit {
        HTLEFT | HTRIGHT => stock(IDC_SIZEWE),
        HTTOP | HTBOTTOM => stock(IDC_SIZENS),
        HTTOPLEFT | HTBOTTOMRIGHT => stock(IDC_SIZENWSE),
        HTTOPRIGHT | HTBOTTOMLEFT => stock(IDC_SIZENESW),
        _ => stock(IDC_ARROW),
    }
}

/// The four-headed arrow the keyboard's move and size show.
pub fn size_all_cursor() -> usize {
    stock(IDC_SIZEALL)
}

/// DefWindowProc's WM_MOUSEACTIVATE: a child hands it to its parent, whose nonzero answer is its
/// own; MA_ACTIVATE otherwise. (Windows 2000's answers MA_NOACTIVATE for a left press on the
/// caption, its move loop activating the window; F2K's move loop ([`crate::movesize`]) takes no
/// part in the activation, which the press makes, the window active as the loop begins either way.)
pub fn mouse_activate_default(window: usize, wparam: u32, lparam: i32) -> i32 {
    if let Some(parent) = child_parent(window) {
        let answer = message::send(parent, WM_MOUSEACTIVATE, wparam, lparam).unwrap_or(0);
        if answer != 0 {
            return answer;
        }
    }
    MA_ACTIVATE as i32
}

/// DefWindowProc's WM_MOUSEWHEEL: a child hands it to its parent (whose answer is its own), as
/// Windows 2000's does, so a turn over a control that does not scroll reaches the window that
/// does; 0 for a top-level window.
pub fn mouse_wheel_default(window: usize, wparam: u32, lparam: i32) -> i32 {
    child_parent(window).map_or(0, |parent| {
        message::send(parent, WM_MOUSEWHEEL, wparam, lparam).unwrap_or(0)
    })
}

/// DefWindowProc's WM_CANCELMODE, its capture part: the capture released when the window has it.
pub fn cancel_capture(window: usize) {
    if window != 0 && get_capture() == window {
        release_capture();
    }
}

#[cfg(test)]
mod tests {
    use core::cell::RefCell;

    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::imports::host::{procedure, INPUTS, KEYS, LAST_ERROR, TRACKED};
    use crate::window::create_window_ex_a;

    std::thread_local! {
        /// The WM_MOUSEWHEELs the parent's procedure received: the window, wParam, lParam.
        static WHEELS: RefCell<std::vec::Vec<(u32, u32, i32)>> =
            const { RefCell::new(std::vec::Vec::new()) };
    }

    fn parent_proc(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        if message == WM_MOUSEWHEEL {
            WHEELS.with(|wheels| wheels.borrow_mut().push((window, wparam, lparam)));
            return 7;
        }
        crate::defwindow::def_window_proc_a(window as usize, message, wparam, lparam)
    }

    fn plain_proc(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        crate::defwindow::def_window_proc_a(window as usize, message, wparam, lparam)
    }

    /// A window of the class `name` (registered with `proc`), of `style`, child of `parent`.
    fn window_of(name: &core::ffi::CStr, proc: usize, style: u32, parent: usize) -> usize {
        let class = WndClass {
            wnd_proc: proc,
            class_name: name.as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the test's own, and its name.
        let window = unsafe {
            register_class_a(&class);
            create_window_ex_a(
                0,
                name.as_ptr().cast(),
                core::ptr::null(),
                style,
                10,
                10,
                100,
                80,
                parent,
                0,
                0,
                0,
            )
        };
        assert_ne!(window, 0);
        window
    }

    /// The edmouse fixture's wheelsl: a child's unhandled WM_MOUSEWHEEL goes to its parent, whose
    /// answer is the child's; a top-level window's answers 0.
    #[test]
    fn a_childs_wheel_goes_to_its_parent() {
        let parent = window_of(
            c"F2KWheelParent",
            procedure(parent_proc) as usize,
            WS_VISIBLE,
            0,
        );
        let child = window_of(
            c"F2KWheelChild",
            procedure(plain_proc) as usize,
            WS_CHILD | WS_VISIBLE,
            parent,
        );
        let wparam = 120 << 16;
        assert_eq!(mouse_wheel_default(child, wparam, 0x0010_0020), 7);
        let wheels = WHEELS.with(|wheels| wheels.borrow().clone());
        assert_eq!(wheels, [(parent as u32, wparam, 0x0010_0020)]);
        assert_eq!(mouse_wheel_default(parent, wparam, 0), 0);
    }

    /// The double-click time and the swap go to the kernel and back (the cursor capture's dblclk
    /// and swap sections: the host's kernel keeps the same rules).
    ///
    /// Pins: user32.GetDoubleClickTime, user32.SetDoubleClickTime, user32.SwapMouseButton
    #[test]
    fn the_settings_go_to_the_kernel() {
        assert_eq!(get_double_click_time(), 500);
        assert_eq!(set_double_click_time(700), 1);
        assert_eq!(get_double_click_time(), 700);
        assert_eq!(set_double_click_time(0), 1);
        assert_eq!(get_double_click_time(), 500);
        assert_eq!(swap_mouse_button(1), 0);
        assert_eq!(swap_mouse_button(1), 1);
        assert_eq!(crate::display::get_system_metrics(23), 1, "SM_SWAPBUTTON");
        assert_eq!(swap_mouse_button(0), 1);
        assert_eq!(crate::display::get_system_metrics(23), 0);
    }

    /// mouse_event is one SendInput MOUSEINPUT of its fields.
    ///
    /// Pins: user32.mouse_event
    #[test]
    fn mouse_event_is_sendinputs() {
        mouse_event(MOUSEEVENTF_MOVE, -5i32 as u32, 7, 120, 0x55);
        let input = INPUTS.with(|inputs| *inputs.borrow().last().unwrap());
        assert_eq!(input.kind, INPUT_MOUSE);
        let mouse = input.mouse();
        assert_eq!(
            (
                mouse.dx,
                mouse.dy,
                mouse.data,
                mouse.flags,
                mouse.extra_info
            ),
            (-5, 7, 120, MOUSEEVENTF_MOVE, 0x55)
        );
    }

    /// TrackMouseEvent and GetMouseMovePointsEx check their structures' sizes and counts before the
    /// kernel sees them (the cursor capture's 87s).
    ///
    /// Pins: user32.TrackMouseEvent, user32.GetMouseMovePointsEx
    #[test]
    fn the_sizes_are_checked() {
        for size in [0, 20] {
            let mut tme = TrackMouseEvent {
                cb_size: size,
                flags: TME_LEAVE,
                ..TrackMouseEvent::default()
            };
            LAST_ERROR.with(|error| error.set(0));
            // SAFETY: the test's structure.
            assert_eq!(unsafe { track_mouse_event(&mut tme) }, 0);
            assert_eq!(
                LAST_ERROR.with(|error| error.get()),
                ERROR_INVALID_PARAMETER
            );
        }
        let mut tme = TrackMouseEvent {
            cb_size: 16,
            flags: TME_LEAVE,
            hwnd: 0x10,
            hover_time: 0,
        };
        // SAFETY: the test's structure.
        assert_eq!(unsafe { track_mouse_event(&mut tme) }, 1);
        assert_eq!(
            TRACKED.with(|tracked| *tracked.borrow().last().unwrap()),
            tme
        );
        let point = MouseMovePoint::default();
        let mut points = [MouseMovePoint::default(); 65];
        for (size, count) in [(8, 64), (16, 65)] {
            // SAFETY: the test's point and buffer of 65.
            let got =
                unsafe { get_mouse_move_points_ex(size, &point, points.as_mut_ptr(), count, 1) };
            assert_eq!(got, -1);
            assert_eq!(
                LAST_ERROR.with(|error| error.get()),
                ERROR_INVALID_PARAMETER
            );
        }
    }

    /// DragDetect with the left button up answers FALSE at once, taking no capture.
    ///
    /// Pins: user32.DragDetect
    #[test]
    fn no_button_no_drag() {
        KEYS.with(|keys| keys.borrow_mut()[VK_LBUTTON as usize] = 0);
        assert_eq!(drag_detect(0x10, 5, 5), 0);
        assert_eq!(get_capture(), 0);
    }

    /// WM_SETCURSOR's default beeps on a press over HTERROR, and sets nothing then for a class
    /// without a cursor.
    #[test]
    fn a_press_on_a_disabled_window_beeps() {
        let window = window_of(c"F2KBeep", procedure(plain_proc) as usize, WS_VISIBLE, 0);
        let lparam = (HTERROR & 0xFFFF | WM_LBUTTONDOWN << 16) as i32;
        assert_eq!(set_cursor_default(window, window as u32, lparam), 0);
    }
}
