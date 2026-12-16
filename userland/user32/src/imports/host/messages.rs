//! The message reads and calls, focus, activation and capture.

use rtl::status::*;
use rtl::user::*;

use super::*;

/// GetMessage's and PeekMessage's read into the receipt: sent messages delivered first
/// ([`deliver_sent`]), then the posted ones the filter takes, WM_QUIT, WM_PAINT.
fn take(receipt: *mut Receipt, window: usize, min: u32, max: u32, flags: u32) -> u32 {
    let remove = flags & PM_REMOVE != 0;
    let kinds = flags >> 16;
    let takes = |msg: &Msg| {
        (window == 0 || msg.hwnd as usize == window)
            && ((min == 0 && max == 0) || (min <= msg.message && msg.message <= max))
    };
    let mut answer = Receipt::default();
    if window != 0 && wm(|wm| wm.window(window).is_err()) {
        return STATUS_INVALID_HANDLE;
    }
    deliver_sent();
    wm(|wm| {
        answer.kind = RECEIVED_NONE;
        let mut extra_info = 0;
        if kinds == QS_SENDMESSAGE {
            return Ok(());
        }
        if let Some(at) = wm.posted.iter().position(takes) {
            answer.kind = RECEIVED_MESSAGE;
            answer.msg = wm.posted[at];
            extra_info = wm.posted_extra[at];
            if remove {
                wm.posted.remove(at);
                wm.posted_extra.remove(at);
            }
        } else if let Some(code) = wm.quit {
            answer.kind = RECEIVED_QUIT;
            answer.msg = Msg {
                message: WM_QUIT,
                wparam: code,
                ..Msg::default()
            };
            if remove {
                wm.quit = None;
            }
        } else if let Some(w) = wm
            .windows
            .iter()
            .find(|w| w.alive && w.update.is_some() && (window == 0 || w.handle as usize == window))
        {
            answer.kind = RECEIVED_MESSAGE;
            answer.msg = Msg {
                hwnd: w.handle,
                message: WM_PAINT,
                ..Msg::default()
            };
        }
        if answer.kind != RECEIVED_NONE {
            wm.message_time = answer.msg.time;
            wm.message_pos =
                (answer.msg.pt.x as u16 as u32) | ((answer.msg.pt.y as u16 as u32) << 16);
            wm.message_extra_info = extra_info;
        }
        Ok(())
    })
    .map(|()| {
        // SAFETY: the caller's receipt.
        unsafe { receipt.write(answer) };
        STATUS_SUCCESS
    })
    .unwrap_or_else(|status| status)
}

pub unsafe extern "system" fn NtUserGetMessage(
    receipt: *mut Receipt,
    window: usize,
    min: u32,
    max: u32,
) -> u32 {
    let status = take(receipt, window, min, max, PM_REMOVE);
    // SAFETY: the caller's receipt, written above when the status is a success.
    if status == STATUS_SUCCESS && unsafe { (*receipt).kind } == RECEIVED_NONE {
        panic!("GetMessage would wait: the stand-ins' queue is empty");
    }
    status
}

pub unsafe extern "system" fn NtUserPeekMessage(
    receipt: *mut Receipt,
    window: usize,
    min: u32,
    max: u32,
    flags: u32,
) -> u32 {
    take(receipt, window, min, max, flags)
}

pub unsafe extern "system" fn NtUserMessageCall(
    window: usize,
    _message: u32,
    _wparam: u32,
    _lparam: i32,
    proc: *mut u32,
    result: *mut i32,
    _timeout: *const SendTimeout,
) -> u32 {
    let found = wm(|wm| wm.window(window).map(|w| w.proc));
    match found {
        Ok(target) => {
            // SAFETY: the caller's out-pointers.
            unsafe {
                proc.write(target);
                result.write(0);
            }
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// The stand-ins' windows are all the calling thread's: SendNotifyMessage calls their procedure.
pub unsafe extern "system" fn NtUserSendNotifyMessage(
    window: usize,
    _message: u32,
    _wparam: u32,
    _lparam: i32,
    proc: *mut u32,
) -> u32 {
    match wm(|wm| wm.window(window).map(|w| w.proc)) {
        Ok(target) => {
            // SAFETY: the caller's out-pointer.
            unsafe { proc.write(target) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// SendMessageCallback: the stand-ins' windows are the calling thread's, their procedure to call;
/// a window manager's procedure answers 0 at once.
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn NtUserSendMessageCallback(
    window: usize,
    _message: u32,
    _wparam: u32,
    _lparam: i32,
    _callback: u32,
    _data: u32,
    proc: *mut u32,
    result: *mut i32,
) -> u32 {
    match wm(|wm| wm.window(window).map(|w| w.proc)) {
        Ok(target) => {
            // SAFETY: the caller's out-pointers.
            unsafe {
                proc.write(target);
                result.write(0);
            }
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// The stand-ins' queue never waits: something is always new to it.
pub unsafe extern "system" fn NtUserWaitMessage() -> u32 {
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserDispatchMessage(msg: *const Msg, proc: *mut u32) -> u32 {
    // SAFETY: the caller's message.
    let msg = unsafe { msg.read() };
    let target = if msg.message == WM_TIMER && msg.lparam != 0 {
        Ok(msg.lparam as u32)
    } else if msg.hwnd == 0 {
        Ok(0)
    } else {
        wm(|wm| wm.window(msg.hwnd as usize).map(|w| w.proc))
    };
    match target {
        Ok(target) => {
            // SAFETY: the caller's out-pointer.
            unsafe { proc.write(target) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserCallOneParam(
    param: u32,
    routine: u32,
    result: *mut u32,
) -> u32 {
    if let Some(answer) = enum_formats(routine, param) {
        return match answer {
            Ok(value) => {
                // SAFETY: the caller's out-pointer.
                unsafe { result.write(value) };
                STATUS_SUCCESS
            }
            Err(status) => status,
        };
    }
    let answer = wm(|wm| match routine {
        ONE_PARAM_POST_QUIT_MESSAGE => {
            wm.quit = Some(param);
            Ok(0)
        }
        ONE_PARAM_REPLY_MESSAGE | ONE_PARAM_IN_SEND_MESSAGE => Ok(0),
        ONE_PARAM_SHOW_CURSOR => {
            wm.cursor_level += if param != 0 { 1 } else { -1 };
            Ok(wm.cursor_level as u32)
        }
        // The posted messages alone, held and new alike.
        ONE_PARAM_GET_QUEUE_STATUS => {
            let held = match wm.posted.is_empty() && wm.quit.is_none() {
                true => 0,
                false => QS_POSTMESSAGE & param,
            };
            Ok(held << 16 | held)
        }
        // The stand-ins' windows are the calling thread's, which is never hung.
        ONE_PARAM_IS_HUNG_APP_WINDOW => wm.window(param as usize).map(|_| 0),
        // The host has no mouse: the mouse's metrics are 0.
        ONE_PARAM_GET_SYSTEM_METRICS if matches!(param, 19 | 43 | 75) => Ok(0),
        ONE_PARAM_GET_SYSTEM_METRICS if param == 23 => Ok(wm.swapped as u32),
        ONE_PARAM_SET_DOUBLE_CLICK_TIME => {
            wm.double_click = param.min(5000);
            Ok(1)
        }
        ONE_PARAM_GET_DOUBLE_CLICK_TIME => Ok(match wm.double_click {
            0 => 500,
            ms => ms,
        }),
        ONE_PARAM_SWAP_MOUSE_BUTTON => Ok(core::mem::replace(&mut wm.swapped, param != 0) as u32),
        ONE_PARAM_SET_MESSAGE_EXTRA_INFO => {
            Ok(core::mem::replace(&mut wm.message_extra_info, param))
        }
        _ => Err(STATUS_INVALID_PARAMETER),
    });
    match answer {
        Ok(value) => {
            // SAFETY: the caller's out-pointer.
            unsafe { result.write(value) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserCallHwndLock(window: usize, routine: u32) -> u32 {
    let status = wm(|wm| {
        let (update, handle, proc) = match wm.window(window) {
            Ok(w) => (w.update.is_some(), w.handle, w.proc),
            Err(status) => return status,
        };
        match routine {
            HWND_LOCK_UPDATE_WINDOW => {}
            HWND_LOCK_SET_FOREGROUND_WINDOW => {
                wm.activate(handle);
                return STATUS_SUCCESS;
            }
            HWND_LOCK_ACTIVATE_FOCUS => {
                if wm.active == handle {
                    wm.move_focus(handle);
                }
                return STATUS_SUCCESS;
            }
            _ => return STATUS_INVALID_PARAMETER,
        }
        if update {
            wm.sent.push_back(HostSent {
                hwnd: handle,
                message: WM_PAINT,
                wparam: 0,
                lparam: 0,
                proc,
            });
        }
        STATUS_SUCCESS
    });
    deliver_sent();
    status
}

/// The window a focus or activation service names: 0 for none, a live window, or
/// STATUS_INVALID_HANDLE.
fn named(wm: &mut Wm, window: usize) -> Result<u32, u32> {
    if window == 0 {
        return Ok(0);
    }
    wm.window(window).map(|w| w.handle)
}

pub unsafe extern "system" fn NtUserSetFocus(window: usize, previous: *mut u32) -> u32 {
    let status = wm(|wm| {
        let handle = match named(wm, window) {
            Ok(handle) => handle,
            Err(status) => return status,
        };
        let disabled = handle != 0 && wm.window(window).is_ok_and(|w| w.style & WS_DISABLED != 0);
        let answer = if disabled {
            0
        } else {
            let old = wm.focus;
            wm.move_focus(handle);
            old
        };
        // SAFETY: the caller's out-pointer.
        unsafe { previous.write(answer) };
        STATUS_SUCCESS
    });
    deliver_sent();
    status
}

/// The capture to `window` (0 releases it): WM_CAPTURECHANGED to the window that had it.
pub unsafe extern "system" fn NtUserSetCapture(window: usize, previous: *mut u32) -> u32 {
    let status = wm(|wm| {
        let handle = match named(wm, window) {
            Ok(handle) => handle,
            Err(status) => return status,
        };
        let old = wm.capture;
        wm.capture = handle;
        if old != 0 && old != handle {
            wm.send(old, WM_CAPTURECHANGED, 0, handle as i32);
        }
        // SAFETY: the caller's out-pointer.
        unsafe { previous.write(old) };
        STATUS_SUCCESS
    });
    deliver_sent();
    status
}

/// The cursor's shape set; the one it replaces answered.
pub unsafe extern "system" fn NtUserSetCursor(cursor: usize, previous: *mut u32) -> u32 {
    let had = wm(|wm| core::mem::replace(&mut wm.cursor, cursor as u32));
    // SAFETY: the caller's out-pointer.
    unsafe { previous.write(had) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserSetActiveWindow(window: usize, previous: *mut u32) -> u32 {
    let status = wm(|wm| {
        let handle = match named(wm, window) {
            Ok(handle) => handle,
            Err(status) => return status,
        };
        let old = wm.active;
        wm.activate(handle);
        // SAFETY: the caller's out-pointer.
        unsafe { previous.write(old) };
        STATUS_SUCCESS
    });
    deliver_sent();
    status
}

pub unsafe extern "system" fn NtUserGetForegroundWindow(window: *mut u32) -> u32 {
    let answer = wm(|wm| wm.foreground);
    // SAFETY: the caller's out-pointer.
    unsafe { window.write(answer) };
    STATUS_SUCCESS
}

pub unsafe extern "system" fn NtUserGetThreadState(routine: u32, result: *mut u32) -> u32 {
    let answer = wm(|wm| match routine {
        THREAD_STATE_FOCUS_WINDOW => Ok(wm.focus),
        THREAD_STATE_ACTIVE_WINDOW => Ok(wm.active),
        THREAD_STATE_MESSAGE_TIME => Ok(wm.message_time),
        THREAD_STATE_MESSAGE_POS => Ok(wm.message_pos),
        THREAD_STATE_EXTRA_INFO => Ok(wm.message_extra_info),
        THREAD_STATE_CAPTURE_WINDOW => Ok(wm.capture),
        THREAD_STATE_CURSOR_POS => Ok(wm.cursor_pos),
        THREAD_STATE_CURSOR => Ok(wm.cursor),
        _ => Err(STATUS_INVALID_PARAMETER),
    });
    match answer {
        Ok(value) => {
            // SAFETY: the caller's out-pointer.
            unsafe { result.write(value) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

pub unsafe extern "system" fn NtUserCallHwndParamLock(
    window: usize,
    param: u32,
    routine: u32,
    result: *mut u32,
) -> u32 {
    let status = wm(|wm| {
        if routine == HWND_PARAM_LOCK_SHOW_OWNED_POPUPS {
            if let Err(status) = wm.window(window) {
                return status;
            }
            let show = param != 0;
            let reason = if show {
                SW_PARENTOPENING
            } else {
                SW_PARENTCLOSING
            };
            // The pop-ups the window owns, taken before any is shown or hidden: a handler may
            // destroy one meanwhile.
            let owned: Vec<u32> = wm
                .windows
                .iter()
                .filter(|w| w.alive && w.parent == DESKTOP_WINDOW && w.owner == window as u32)
                .map(|w| w.handle)
                .collect();
            for handle in owned {
                let (visible, hidden_popup) = match wm.windows.iter().find(|w| w.handle == handle) {
                    Some(w) => (w.visible, w.hidden_popup),
                    None => continue,
                };
                if !((!show && visible) || (show && !visible && hidden_popup)) {
                    continue;
                }
                wm.send(handle, WM_SHOWWINDOW, show as u32, reason);
                if let Some(w) = wm.windows.iter_mut().find(|w| w.handle == handle) {
                    w.hidden_popup = !show;
                    w.visible = show;
                }
            }
            // SAFETY: the caller's out-pointer.
            unsafe { result.write(1) };
            return STATUS_SUCCESS;
        }
        if routine == HWND_PARAM_LOCK_SET_REDRAW {
            return match wm.window(window) {
                Ok(w) => {
                    w.visible = param != 0;
                    // SAFETY: the caller's out-pointer.
                    unsafe { result.write(0) };
                    STATUS_SUCCESS
                }
                Err(status) => status,
            };
        }
        if routine != HWND_PARAM_LOCK_ENABLE_WINDOW {
            return STATUS_INVALID_PARAMETER;
        }
        let (handle, was) = match wm.window(window) {
            Ok(w) => (w.handle, w.style & WS_DISABLED != 0),
            Err(status) => return status,
        };
        if param == 0 {
            wm.send(handle, WM_CANCELMODE, 0, 0);
            if wm.focus == handle {
                wm.move_focus(0);
            }
        }
        if was == (param != 0) {
            if let Ok(w) = wm.window(window) {
                w.style ^= WS_DISABLED;
            }
            wm.send(handle, WM_ENABLE, param, 0);
        }
        // SAFETY: the caller's out-pointer.
        unsafe { result.write(if was { 8 } else { 0 }) };
        STATUS_SUCCESS
    });
    deliver_sent();
    status
}
