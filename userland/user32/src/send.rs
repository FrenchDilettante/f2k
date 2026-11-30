//! The sends: SendMessage, SendMessageTimeout, SendNotifyMessage and SendMessageCallback, each
//! over its win32k service ([`imports`]). [`crate::message`]'s description says how a sent message
//! reaches a procedure of the calling thread's or another thread's, translated between the forms.

use rtl::user::*;
use rtl::window::WINDOW_OTHER_PROCESS;

use crate::message::call;
use crate::{answered, imports, procedure, window, Out};

/// SendMessageCallbackW: the message sent to the window without waiting for its answer, which
/// goes to `callback` (a SENDASYNCPROC: the window, the message, `data` and the answer): a window
/// of the calling thread's has its procedure called, then the callback, before the return;
/// another thread's has it queued for its thread, the callback called once that thread answered,
/// on a later read of the calling thread's (a NULL callback: the answer goes to nobody). TRUE;
/// FALSE with 1400 for a handle naming no window, with ERROR_MESSAGE_SYNC_ONLY for a message
/// carrying a pointer to another thread's window.
#[unsafe(export_name = "f2k_export_SendMessageCallbackW")]
pub extern "system" fn send_message_callback_w(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    callback: u32,
    data: u32,
) -> u32 {
    send_callback(window, message, wparam, lparam, callback, data, false)
}

/// SendMessageCallbackA: SendMessageCallbackW's, for a narrow message.
#[unsafe(export_name = "f2k_export_SendMessageCallbackA")]
pub extern "system" fn send_message_callback_a(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    callback: u32,
    data: u32,
) -> u32 {
    send_callback(window, message, wparam, lparam, callback, data, true)
}

/// SendMessageCallback's core, for a message of the narrow (`ansi`) or wide form (a narrow
/// character message going as wide, as [`send_notify`]'s).
fn send_callback(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    callback: u32,
    data: u32,
    ansi: bool,
) -> u32 {
    if ansi && procedure::char_message(message) {
        let wparam = procedure::char_to_wide(message, wparam);
        return send_callback(window, message, wparam, lparam, callback, data, false);
    }
    let Some(sending) = answered(imports::send_message_callback(
        window, message, wparam, lparam, callback, data,
    )) else {
        return 0;
    };
    let answer = match sending {
        imports::CallbackSend::Queued => return 1,
        imports::CallbackSend::Answered(answer) => answer,
        imports::CallbackSend::Call(proc) => {
            let msg = Msg {
                hwnd: window as u32,
                message,
                wparam,
                lparam,
                ..Msg::default()
            };
            call(proc, Some(ansi), &msg)
        }
    };
    if callback != 0 {
        imports::call_procedure(callback, window as u32, message, data, answer);
    }
    1
}

/// SendMessage's core, for a message of the narrow (`ansi`) or wide form: the window procedure's
/// answer (called here for a window of the calling thread, translated for a procedure of the
/// other form; the kernel's answer otherwise); none with 1400 for a handle naming no window.
pub fn send_as(window: usize, message: u32, wparam: u32, lparam: i32, ansi: bool) -> Option<i32> {
    send_within(window, message, wparam, lparam, ansi, None)
}

/// [`send_as`], another thread's answer waited for no longer than SendMessageTimeout's `timeout`
/// when there is one: none with ERROR_TIMEOUT when it does not come in time.
fn send_within(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    ansi: bool,
    timeout: Option<SendTimeout>,
) -> Option<i32> {
    // A narrow character message goes as wide, the form another thread's queue carries it in; a
    // narrow procedure of the calling thread's gets it back converted ([`call`]).
    if ansi && procedure::char_message(message) {
        let wparam = procedure::char_to_wide(message, wparam);
        return send_within(window, message, wparam, lparam, false, timeout);
    }
    // A text message to another process's window: the window manager carries its text (WM_SETTEXT's
    // there, WM_GETTEXT's back) in the wide form, so a narrow one goes as wide, converted here.
    if ansi
        && matches!(message, WM_SETTEXT | WM_GETTEXT | WM_GETTEXTLENGTH)
        && window::window_data(window).is_ok_and(|data| data.flags & WINDOW_OTHER_PROCESS != 0)
    {
        let mut reached = true;
        let answer =
            procedure::narrow_to_wide(message, wparam, lparam, |message, wparam, lparam| {
                send_within(window, message, wparam, lparam, false, timeout).unwrap_or_else(|| {
                    reached = false;
                    0
                })
            });
        return reached.then_some(answer);
    }
    // While it waits for another thread's answer, the thread handles the messages sent to it, as
    // Windows 2000's SendMessage does: the kernel delivers them by callback.
    let (proc, answer) = answered(imports::message_call_timeout(
        window, message, wparam, lparam, timeout,
    ))?;
    Some(if proc == 0 {
        answer
    } else {
        let msg = Msg {
            hwnd: window as u32,
            message,
            wparam,
            lparam,
            ..Msg::default()
        };
        call(proc, Some(ansi), &msg)
    })
}

/// SendMessageW's core: [`send_as`] for a wide message.
pub fn send(window: usize, message: u32, wparam: u32, lparam: i32) -> Option<i32> {
    send_as(window, message, wparam, lparam, false)
}

/// SendMessageA: the message sent to the window, its procedure's answer; 0 with the last error for
/// a failure.
#[unsafe(export_name = "f2k_export_SendMessageA")]
pub extern "system" fn send_message_a(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    send_as(window, message, wparam, lparam, true).unwrap_or(0)
}

/// SendMessageW: SendMessageA's, for a wide message.
#[unsafe(export_name = "f2k_export_SendMessageW")]
pub extern "system" fn send_message_w(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    send_as(window, message, wparam, lparam, false).unwrap_or(0)
}

/// SendMessageTimeoutW: the message sent to the window, its procedure's answer into `result` (when
/// given); TRUE. A window of the calling thread's is called at once, whatever the timeout, as
/// Windows 2000 calls it; another thread's answer is waited for `timeout` milliseconds, a message
/// its thread has not read by then taken back, and not at all with SMTO_ABORTIFHUNG when that
/// thread is hung (IsHungAppWindow's test): 0 with ERROR_TIMEOUT then, 0 with 1400 for a handle
/// naming no window, `result` 0 for every failure.
///
/// # Safety
///
/// `result` is the caller's DWORD or null, as for the platform's.
#[unsafe(export_name = "f2k_export_SendMessageTimeoutW")]
pub unsafe extern "system" fn send_message_timeout_w(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    flags: u32,
    timeout: u32,
    result: *mut u32,
) -> i32 {
    // SAFETY: the caller's DWORD, or null.
    let result = unsafe { Out::optional(result) };
    send_timeout(
        window, message, wparam, lparam, flags, timeout, result, false,
    )
}

/// SendMessageTimeoutA: SendMessageTimeoutW's, for a narrow message.
///
/// # Safety
///
/// `result` is the caller's DWORD or null, as for the platform's.
#[unsafe(export_name = "f2k_export_SendMessageTimeoutA")]
pub unsafe extern "system" fn send_message_timeout_a(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    flags: u32,
    timeout: u32,
    result: *mut u32,
) -> i32 {
    // SAFETY: the caller's DWORD, or null.
    let result = unsafe { Out::optional(result) };
    send_timeout(
        window, message, wparam, lparam, flags, timeout, result, true,
    )
}

/// SendMessageTimeout's core, for a message of the narrow (`ansi`) or wide form.
#[allow(clippy::too_many_arguments)]
fn send_timeout(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    flags: u32,
    timeout: u32,
    mut result: Option<Out<'_, u32>>,
    ansi: bool,
) -> i32 {
    let limit = SendTimeout { flags, timeout };
    let answer = send_within(window, message, wparam, lparam, ansi, Some(limit));
    if let Some(result) = result.as_mut() {
        result.set(answer.unwrap_or(0) as u32);
    }
    answer.is_some() as i32
}

/// SendNotifyMessageW: the message sent to the window without waiting for its answer: a window
/// of the calling thread's has its procedure called before the return, as SendMessage calls it;
/// another thread's has it queued for its thread, which handles it on its next read. TRUE; FALSE
/// with 1400 for a handle naming no window, with ERROR_MESSAGE_SYNC_ONLY for a message carrying a
/// pointer (WM_SETTEXT...) to another thread's window.
#[unsafe(export_name = "f2k_export_SendNotifyMessageW")]
pub extern "system" fn send_notify_message_w(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> u32 {
    send_notify(window, message, wparam, lparam, false)
}

/// SendNotifyMessageA: SendNotifyMessageW's, for a narrow message.
#[unsafe(export_name = "f2k_export_SendNotifyMessageA")]
pub extern "system" fn send_notify_message_a(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> u32 {
    send_notify(window, message, wparam, lparam, true)
}

/// SendNotifyMessage's core, for a message of the narrow (`ansi`) or wide form (a narrow character
/// message going as wide, as [`send_within`]'s).
fn send_notify(window: usize, message: u32, wparam: u32, lparam: i32, ansi: bool) -> u32 {
    if ansi && procedure::char_message(message) {
        let wparam = procedure::char_to_wide(message, wparam);
        return send_notify(window, message, wparam, lparam, false);
    }
    let Some(proc) = answered(imports::send_notify_message(
        window, message, wparam, lparam,
    )) else {
        return 0;
    };
    if proc != 0 {
        let msg = Msg {
            hwnd: window as u32,
            message,
            wparam,
            lparam,
            ..Msg::default()
        };
        call(proc, Some(ansi), &msg);
    }
    1
}

#[cfg(test)]
mod tests {
    use core::ptr::null_mut;

    use super::*;
    use crate::imports::host::procedure;
    use crate::message::is_hung_app_window;
    use crate::message::tests::*;

    /// SendMessage calls the procedure of a window of the calling thread; a dead window is 1400.
    ///
    /// Pins: user32.SendMessageA, user32.SendMessageW
    #[test]
    fn send_calls_the_procedure_at_once() {
        let window = window();
        assert_eq!(send_message_a(window, WM_USER + 6, 55, 66), 0);
        assert_eq!(send_message_w(window, WM_USER + 6, 55, 66), 0);
        assert_eq!(
            seen(),
            [
                (window as u32, WM_USER + 6, 55, 66),
                (window as u32, WM_USER + 6, 55, 66)
            ]
        );
        arm();
        assert_eq!(send_message_w(0x7FFF_FFFC, WM_USER, 0, 0), 0);
        assert_eq!(last_error(), 1400);
    }

    /// SendMessageTimeout to a window of the calling thread calls its procedure at once, whatever
    /// the timeout, its answer into the result when one is given; a dead window is 1400, the
    /// result 0. SendNotifyMessage calls it before the return too.
    ///
    /// Pins: user32.SendMessageTimeoutW, user32.SendMessageTimeoutA, user32.SendNotifyMessageW,
    /// user32.SendNotifyMessageA
    #[test]
    fn the_timed_and_notifying_sends_call_the_thread_s_own_window() {
        let window = window();
        let mut result = UNSET;
        arm();
        // SAFETY: the tests' own DWORD.
        let answer = unsafe {
            send_message_timeout_w(window, WM_USER + 30, 3, 4, SMTO_NORMAL, 0, &mut result)
        };
        assert_eq!((answer, result, last_error()), (1, 0, UNSET));
        // SAFETY: no result pointer.
        let answer = unsafe {
            send_message_timeout_a(
                window,
                WM_USER + 30,
                5,
                6,
                SMTO_ABORTIFHUNG,
                1000,
                null_mut(),
            )
        };
        assert_eq!(answer, 1);
        assert_eq!(send_notify_message_w(window, WM_USER + 30, 1, 2), 1);
        assert_eq!(send_notify_message_a(window, WM_USER + 30, 7, 8), 1);
        assert_eq!(
            seen(),
            [
                (window as u32, WM_USER + 30, 3, 4),
                (window as u32, WM_USER + 30, 5, 6),
                (window as u32, WM_USER + 30, 1, 2),
                (window as u32, WM_USER + 30, 7, 8),
            ]
        );
        result = UNSET;
        // SAFETY: the tests' own DWORD.
        let answer = unsafe {
            send_message_timeout_w(0x7FFF_FFFC, WM_USER, 1, 1, SMTO_NORMAL, 1000, &mut result)
        };
        assert_eq!((answer, result, last_error()), (0, 0, 1400));
        arm();
        assert_eq!(send_notify_message_w(0x7FFF_FFFC, WM_USER, 1, 2), 0);
        assert_eq!(last_error(), 1400);
        arm();
        assert_eq!(is_hung_app_window(window), 0);
        assert_eq!(last_error(), UNSET);
        assert_eq!(is_hung_app_window(0x7FFF_FFFC), 0);
        assert_eq!(last_error(), 1400);
    }

    fn callback_recorder(window: u32, message: u32, data: u32, result: i32) -> i32 {
        SEEN.with(|seen| {
            seen.borrow_mut()
                .push((window, message, data | 0x8000_0000, result))
        });
        0
    }

    /// SendMessageCallback to a window of the calling thread: the procedure, then the callback
    /// with the window, the message, the data and the procedure's answer, before the return; no
    /// callback with a NULL one; 1400 for a handle naming no window.
    ///
    /// Pins: user32.SendMessageCallbackW, user32.SendMessageCallbackA
    #[test]
    fn a_callback_send_calls_the_procedure_then_the_callback() {
        let window = window();
        let callback = procedure(callback_recorder);
        arm();
        assert_eq!(
            send_message_callback_w(window, WM_USER + 30, 1, 2, callback, 0x11),
            1
        );
        assert_eq!(
            send_message_callback_a(window, WM_USER + 30, 3, 4, 0, 0x22),
            1
        );
        assert_eq!(last_error(), UNSET);
        assert_eq!(
            seen(),
            [
                (window as u32, WM_USER + 30, 1, 2),
                (window as u32, WM_USER + 30, 0x8000_0011, 0),
                (window as u32, WM_USER + 30, 3, 4),
            ]
        );
        assert_eq!(
            send_message_callback_w(0x7FFF_FFFC, WM_USER, 1, 2, callback, 0),
            0
        );
        assert_eq!(last_error(), 1400);
        assert!(seen().is_empty());
    }
}
