//! win32k's message services, and the window procedures they answer.

use rtl::status::{checked, written, NtStatus};
use rtl::user::{Msg, Receipt, SendTimeout};

use super::raw;

/// NtUserPostMessage: a message posted to `window`'s thread.
pub fn post_message(window: usize, message: u32, wparam: u32, lparam: i32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserPostMessage(window, message, wparam, lparam) })
}

/// NtUserPostThreadMessage: a message posted to the thread whose id is `thread`.
pub fn post_thread_message(
    thread: u32,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserPostThreadMessage(thread, message, wparam, lparam) })
}

/// NtUserGetMessage: the next message the filter takes, waiting for one, into `receipt`.
pub fn get_message(
    receipt: &mut Receipt,
    window: usize,
    min: u32,
    max: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the local receipt.
    checked(unsafe { raw::NtUserGetMessage(receipt, window, min, max) })
}

/// NtUserPeekMessage: the next message the filter and `flags` (PM_*, the PM_QS_ kinds) take, into
/// `receipt` (RECEIVED_NONE when there is none).
pub fn peek_message(
    receipt: &mut Receipt,
    window: usize,
    min: u32,
    max: u32,
    flags: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the kernel writes the local receipt.
    checked(unsafe { raw::NtUserPeekMessage(receipt, window, min, max, flags) })
}

/// NtUserMessageCall: SendMessage's kernel side, with SendMessageTimeout's `timeout` (none for
/// SendMessage): the window procedure to call for a window of the calling thread's (nonzero), or 0
/// and the answer (messages sent to the thread while it waits are delivered by callback inside);
/// STATUS_TIMEOUT as a failure when another thread's answer did not come in time (or its thread is
/// hung, with SMTO_ABORTIFHUNG).
pub fn message_call_timeout(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    timeout: Option<SendTimeout>,
) -> Result<(u32, i32), NtStatus> {
    let (mut proc, mut result) = (0u32, 0i32);
    let limit = timeout
        .as_ref()
        .map_or(core::ptr::null(), core::ptr::from_ref);
    // SAFETY: the kernel writes the two locals and reads the local timeout, when there is one.
    let status = unsafe {
        raw::NtUserMessageCall(
            window,
            message,
            wparam,
            lparam,
            &raw mut proc,
            &raw mut result,
            limit,
        )
    };
    match status {
        rtl::status::STATUS_TIMEOUT => Err(NtStatus(status)),
        _ => {
            checked(status)?;
            Ok((proc, result))
        }
    }
}

/// NtUserSendNotifyMessage: SendNotifyMessage's kernel side: the window procedure to call for a
/// window of the calling thread's (nonzero), or 0 (the message queued for another thread's
/// window, or answered).
pub fn send_notify_message(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|proc| unsafe { raw::NtUserSendNotifyMessage(window, message, wparam, lparam, proc) })
}

/// What NtUserSendMessageCallback did with a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallbackSend {
    /// A window of the calling thread's: user32 calls this procedure, then the callback.
    Call(u32),
    /// Answered at once (a window whose procedure is the window manager's): user32 calls the
    /// callback with the answer.
    Answered(i32),
    /// Queued for another thread's window: its answer reaches the callback on a later read.
    Queued,
}

/// NtUserSendMessageCallback: SendMessageCallback's kernel side, the message sent with the
/// callback `callback` and its data `data` (see [`CallbackSend`]).
pub fn send_message_callback(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
    callback: u32,
    data: u32,
) -> Result<CallbackSend, NtStatus> {
    let (mut proc, mut result) = (0u32, 0i32);
    // SAFETY: the kernel writes the two locals.
    let status = unsafe {
        raw::NtUserSendMessageCallback(
            window,
            message,
            wparam,
            lparam,
            callback,
            data,
            &raw mut proc,
            &raw mut result,
        )
    };
    if status == rtl::status::STATUS_PENDING {
        return Ok(CallbackSend::Queued);
    }
    checked(status)?;
    Ok(match proc {
        0 => CallbackSend::Answered(result),
        _ => CallbackSend::Call(proc),
    })
}

/// NtUserWaitForInputIdle: the process `process` names checked to be one open with
/// PROCESS_QUERY_INFORMATION (WaitForInputIdle's check of the handle).
pub fn wait_for_input_idle(process: usize, milliseconds: u32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserWaitForInputIdle(process, milliseconds) })
}

/// NtUserWaitMessage: the calling thread waits until something new comes to its queue.
pub fn wait_message() -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserWaitMessage() })
}

/// NtUserDispatchMessage: the procedure DispatchMessage calls with `msg` (0 for none).
pub fn dispatch_target(msg: &Msg) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the local message and writes the local procedure.
    written(|proc| unsafe { raw::NtUserDispatchMessage(msg, proc) })
}

/// NtUserCallOneParam: the routine `routine` (rtl::user's ONE_PARAM_*) with `param`: its result.
pub fn call_one_param(param: u32, routine: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local result.
    written(|result| unsafe { raw::NtUserCallOneParam(param, routine, result) })
}

/// NtUserCallHwndLock: the routine `routine` (rtl::user's HWND_LOCK_*) on `window`.
pub fn call_hwnd_lock(window: usize, routine: u32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserCallHwndLock(window, routine) })
}

/// The window procedure (or TimerProc) `proc` the kernel answered, called with a message: its
/// answer.
pub fn call_procedure(proc: u32, window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
    // SAFETY: `proc` is an address the kernel answered for the message: a window procedure a class
    // was registered with, or a TimerProc a timer was set with, both the program's own functions
    // of that shape.
    unsafe { raw::call_procedure(proc, window, message, wparam, lparam) }
}
