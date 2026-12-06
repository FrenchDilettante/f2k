//! The message loop: GetMessage, PeekMessage, PostMessage, PostThreadMessage, PostQuitMessage,
//! InSendMessage, DispatchMessage, TranslateMessage, WaitMessage, MsgWaitForMultipleObjects,
//! GetMessageTime and GetMessagePos, IsHungAppWindow, RegisterWindowMessage, SetTimer and
//! KillTimer; each over its win32k service ([`imports`]). The sends (SendMessage,
//! SendMessageTimeout, SendNotifyMessage, SendMessageCallback) are [`crate::send`]'s, the default
//! window procedure (DefWindowProc) [`crate::defwindow`]'s, both named here too.
//!
//! A message the window manager sends to one of the calling thread's windows while it decides
//! (CreateWindowEx's, DestroyWindow's, ShowWindow's...) reaches its procedure by a callback from
//! inside the service, as on Windows 2000 ([`crate::callback`]), and its answer goes back to the
//! decision. So does a message another thread sends, from inside the receiving thread's own calls:
//! win32k's GetMessage and PeekMessage services deliver the sent messages they find by callback,
//! then answer a receipt (rtl::user::Receipt: a posted message, WM_QUIT, or none), as Windows
//! 2000's xxxReceiveMessage delivers them; so do WaitMessage and a thread's wait for another
//! thread's answer.
//!
//! SendMessage to a window of the calling thread calls its procedure here, as Windows 2000's
//! user32 does; to another thread's window the kernel waits for that thread's answer, delivering
//! the messages sent to the waiting thread meanwhile by callback, so two threads sending to each
//! other do not deadlock. A message
//! reaches a procedure of the other form than its sender's translated ([`procedure`]): SendMessageA
//! and DispatchMessageA hand over narrow messages, SendMessageW and DispatchMessageW wide ones, the
//! window manager wide ones; another thread's message reaches the procedure as it was sent. The A
//! and W forms of the reads and the posts are the same calls: no posted message carries text (a
//! post of a message whose lParam points at a text or a structure fails, ERROR_MESSAGE_SYNC_ONLY).
//! WM_COPYDATA sent to another process's window carries its data through the window manager, as
//! WM_SETTEXT's text does: the receiver's procedure reads its own copy.
//! SendMessageTimeout and SendNotifyMessage call a window of the calling thread here too; another
//! thread's answer the first waits no longer than its timeout for, the second not at all.

use rtl::edge::{In, InStr};
use rtl::status::NtStatus;
use rtl::user::*;

pub use crate::defwindow::{
    def_window_proc_a,
    def_window_proc_w,
    default_procedure,
    window_text,
    WindowText,
};
use crate::procedure::{self, Procedure};
pub use crate::send::*;
use crate::{answered, failed, failed_with, imports, window, window_error, Out};

/// The procedure `proc` a sent message names (a callback's), called with its
/// message (the window manager's are wide: a narrow procedure's creation messages are translated,
/// and a text another process's message carries, `carried_text`); its answer. `msg` is a copy: no
/// reference to where it came from is held while the procedure runs, which may write the structure
/// its lParam points at (WM_NCCREATE's CREATESTRUCT).
pub fn invoke(proc: u32, msg: Msg, carried_text: bool) -> i32 {
    if proc == 0 {
        default_procedure(
            msg.hwnd as usize,
            msg.message,
            msg.wparam,
            msg.lparam,
            false,
        )
    } else {
        // The window manager's own messages, a text another process's message carries, and a
        // character another thread sent (a narrow sender's converted on the way in) are wide.
        let wide = matches!(msg.message, WM_NCCREATE | WM_CREATE)
            || carried_text
            || procedure::char_message(msg.message);
        call(proc, wide.then_some(false), &msg)
    }
}

/// The window procedure `proc` the kernel answered for `msg`'s window, called with the message:
/// translated from the form `from` (narrow when true) when the message is one that carries text
/// and the procedure takes the other form (its window's, read only then); as it is otherwise.
pub(crate) fn call(proc: u32, from: Option<bool>, msg: &Msg) -> i32 {
    let target = match from {
        Some(ansi) if procedure::translates_to(msg.hwnd, msg.message) => Procedure {
            address: proc,
            ansi: window::procedure_is_ansi(msg.hwnd as usize).unwrap_or(ansi),
        },
        _ => {
            return imports::call_procedure(proc, msg.hwnd, msg.message, msg.wparam, msg.lparam);
        }
    };
    procedure::call(
        target,
        from == Some(true),
        msg.hwnd,
        msg.message,
        msg.wparam,
        msg.lparam,
    )
}

/// GetMessageA: the next message the filter takes, waiting for one, into the caller's MSG (the
/// sent messages it finds first delivered); FALSE for WM_QUIT, TRUE for any other, -1 with the
/// last error for a failure (1400 for a filter window there is none of).
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_GetMessageA")]
pub unsafe extern "system" fn get_message_a(
    msg: *mut Msg,
    window: usize,
    min: u32,
    max: u32,
) -> i32 {
    // SAFETY: the caller's MSG.
    let mut msg = unsafe { Out::new(msg) };
    get_message(&mut msg, window, min, max, true)
}

/// GetMessageW: GetMessageA's, the character messages' character as the queue holds it (no
/// message the queue holds carries text).
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_GetMessageW")]
pub unsafe extern "system" fn get_message_w(
    msg: *mut Msg,
    window: usize,
    min: u32,
    max: u32,
) -> i32 {
    // SAFETY: the caller's MSG.
    let mut msg = unsafe { Out::new(msg) };
    get_message(&mut msg, window, min, max, false)
}

/// A message read out of the queue for a caller of the narrow (`ansi`) or wide form: the queue's
/// character messages are wide, a narrow caller's converted ([`procedure::char_to_narrow`]).
fn read_as(msg: Msg, ansi: bool) -> Msg {
    if !ansi {
        return msg;
    }
    Msg {
        wparam: procedure::char_to_narrow(msg.message, msg.wparam),
        ..msg
    }
}

/// GetMessage's core, for a caller of the narrow (`ansi`) or wide form.
fn get_message(out: &mut Out<'_, Msg>, window: usize, min: u32, max: u32, ansi: bool) -> i32 {
    let mut receipt = Receipt::default();
    if answered(imports::get_message(&mut receipt, window, min, max)).is_none() {
        return -1;
    }
    out.set(read_as(receipt.msg, ansi));
    (receipt.kind != RECEIVED_QUIT) as i32
}

/// PeekMessageA: the next message the filter and the PM_ flags take, without waiting, into the
/// caller's MSG (removed with PM_REMOVE; the sent messages found first delivered); TRUE when there
/// was one, FALSE when there was none (the MSG untouched) or for a failure, with the last error.
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_PeekMessageA")]
pub unsafe extern "system" fn peek_message_a(
    msg: *mut Msg,
    window: usize,
    min: u32,
    max: u32,
    flags: u32,
) -> u32 {
    // SAFETY: the caller's MSG.
    let mut msg = unsafe { Out::new(msg) };
    peek_message(&mut msg, window, min, max, flags, true)
}

/// PeekMessageW: PeekMessageA's, the character messages' character as the queue holds it (no
/// message the queue holds carries text).
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_PeekMessageW")]
pub unsafe extern "system" fn peek_message_w(
    msg: *mut Msg,
    window: usize,
    min: u32,
    max: u32,
    flags: u32,
) -> u32 {
    // SAFETY: the caller's MSG.
    let mut msg = unsafe { Out::new(msg) };
    peek_message(&mut msg, window, min, max, flags, false)
}

/// PeekMessage's core, for a caller of the narrow (`ansi`) or wide form.
fn peek_message(
    msg: &mut Out<'_, Msg>,
    window: usize,
    min: u32,
    max: u32,
    flags: u32,
    ansi: bool,
) -> u32 {
    let mut receipt = Receipt::default();
    if answered(imports::peek_message(&mut receipt, window, min, max, flags)).is_none()
        || receipt.kind == RECEIVED_NONE
    {
        return 0;
    }
    msg.set(read_as(receipt.msg, ansi));
    1
}

/// The next message of the calling thread's queue into `msg`, waiting for one (the sent messages
/// found first delivered), as GetMessage takes it with no filter: whether it is not WM_QUIT; none,
/// with the last error, for a failure. The dialog manager's modal loop reads with it.
pub fn next_message(msg: &mut Msg) -> Option<bool> {
    let mut receipt = Receipt::default();
    answered(imports::get_message(&mut receipt, 0, 0, 0))?;
    *msg = receipt.msg;
    Some(receipt.kind != RECEIVED_QUIT)
}

/// Whether the calling thread's queue holds a message PeekMessage would find with no filter (the
/// sent messages found first delivered), leaving it there: the modal loop's test for idleness.
pub fn queue_holds_message() -> bool {
    let mut receipt = Receipt::default();
    imports::peek_message(&mut receipt, 0, 0, 0, PM_NOREMOVE).is_ok()
        && receipt.kind != RECEIVED_NONE
}

/// PostMessageA: PostMessageW's, a character message's character converted to the wide form the
/// queue holds ([`procedure::char_to_wide`]).
#[unsafe(export_name = "f2k_export_PostMessageA")]
pub extern "system" fn post_message_a(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> u32 {
    post_message_w(
        window,
        message,
        procedure::char_to_wide(message, wparam),
        lparam,
    )
}

/// PostMessageW: the message posted to the window's thread (a null window: the calling thread;
/// HWND_BROADCAST: every top-level window); TRUE, or FALSE with 1400 for a handle naming no window.
/// A queue that holds its 10,000 posted messages already refuses the post, FALSE with the last
/// error untouched ([`posted`]).
#[unsafe(export_name = "f2k_export_PostMessageW")]
pub extern "system" fn post_message_w(
    window: usize,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> u32 {
    posted(
        imports::post_message(window, message, wparam, lparam),
        window_error,
    )
}

// ERROR_NOT_ENOUGH_QUOTA: win32k's refusal of a post to a queue that holds its 10,000 posted
// messages already.
use rtl::winerror::ERROR_NOT_ENOUGH_QUOTA;

/// A post's answer: TRUE, or FALSE with the failure's Win32 error (`error` maps it) made the last
/// error; but a full queue's refusal (ERROR_NOT_ENOUGH_QUOTA) leaves the last error as it was, as
/// guimsg `quota` shows Windows 2000's PostMessage does (later versions set 1816).
fn posted(answer: Result<(), NtStatus>, error: fn(NtStatus) -> u32) -> u32 {
    match answer {
        Ok(()) => 1,
        Err(status) if status == NtStatus::from_win32(ERROR_NOT_ENOUGH_QUOTA) => 0,
        Err(status) => {
            imports::set_last_error(error(status));
            0
        }
    }
}

/// PostThreadMessageA: PostThreadMessageW's, a character message's character converted to the
/// wide form the queue holds.
#[unsafe(export_name = "f2k_export_PostThreadMessageA")]
pub extern "system" fn post_thread_message_a(
    thread: u32,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> u32 {
    post_thread_message_w(
        thread,
        message,
        procedure::char_to_wide(message, wparam),
        lparam,
    )
}

/// PostThreadMessageW: a thread message posted to the thread whose id is `thread`; TRUE, or FALSE
/// with ERROR_INVALID_THREAD_ID for an id no thread with a queue has (a full queue's refusal as
/// PostMessageW's).
#[unsafe(export_name = "f2k_export_PostThreadMessageW")]
pub extern "system" fn post_thread_message_w(
    thread: u32,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> u32 {
    posted(
        imports::post_thread_message(thread, message, wparam, lparam),
        imports::dos_error,
    )
}

/// PostQuitMessage: WM_QUIT with the exit code left for the calling thread's next read (made when
/// the read finds nothing posted before it).
#[unsafe(export_name = "f2k_export_PostQuitMessage")]
pub extern "system" fn post_quit_message(code: i32) {
    let _ = imports::call_one_param(code as u32, ONE_PARAM_POST_QUIT_MESSAGE);
}

/// InSendMessage: whether the message the calling thread's procedure is handling was sent by
/// another thread (TRUE), rather than posted, or sent by the thread itself or by the window manager
/// on the thread's own call (FALSE); the last error untouched.
#[unsafe(export_name = "f2k_export_InSendMessage")]
pub extern "system" fn in_send_message() -> u32 {
    imports::call_one_param(0, ONE_PARAM_IN_SEND_MESSAGE).unwrap_or(0)
}

/// ReplyMessage: the message the calling thread's procedure is handling answered `result` now,
/// its sender woken before the procedure returns; TRUE when another thread sent it and waits for
/// the answer, FALSE otherwise (no send, the thread's own, a notification, or answered already);
/// the last error untouched.
#[unsafe(export_name = "f2k_export_ReplyMessage")]
pub extern "system" fn reply_message(result: i32) -> u32 {
    imports::call_one_param(result as u32, ONE_PARAM_REPLY_MESSAGE).unwrap_or(0)
}

/// GetQueueStatus: the kinds of message among `flags` the calling thread's queue holds now (the
/// high word) and those given it since a read or this call last looked for them and still held
/// (the low word), the latter then no longer new, as Windows 2000's.
#[unsafe(export_name = "f2k_export_GetQueueStatus")]
pub extern "system" fn get_queue_status(flags: u32) -> u32 {
    imports::call_one_param(flags, ONE_PARAM_GET_QUEUE_STATUS).unwrap_or(0)
}

/// GetInputState: whether a key or a mouse button's message came to the calling thread's queue
/// since it last looked and is still there, as Windows 2000's _GetInputState asks
/// _GetQueueStatus for QS_KEY and QS_MOUSEBUTTON (so they are no longer new after it).
#[unsafe(export_name = "f2k_export_GetInputState")]
pub extern "system" fn get_input_state() -> u32 {
    (get_queue_status(QS_KEY | QS_MOUSEBUTTON) & 0xFFFF != 0) as u32
}

/// The wait's failure (winbase.h's WAIT_FAILED).
pub(crate) const WAIT_FAILED: u32 = 0xFFFF_FFFF;

/// MsgWaitForMultipleObjects: [`msg_wait_for_multiple_objects_ex`]'s, `wait_all` its
/// MWMO_WAITALL.
///
/// # Safety
///
/// The caller's handles, `count` of them.
#[unsafe(export_name = "f2k_export_MsgWaitForMultipleObjects")]
pub unsafe extern "system" fn msg_wait_for_multiple_objects(
    count: u32,
    handles: *const u32,
    wait_all: u32,
    milliseconds: u32,
    wake_mask: u32,
) -> u32 {
    let flags = if wait_all != 0 { MWMO_WAITALL } else { 0 };
    msg_wait(count, handles, milliseconds, wake_mask, flags)
}

/// MsgWaitForMultipleObjectsEx: the calling thread waits for one of the objects its handles name
/// to be signaled (WAIT_OBJECT_0 + its index, WAIT_ABANDONED_0 + it for an abandoned mutex), for
/// input of the wake mask's kinds to come to its queue since a read last looked for it
/// (WAIT_OBJECT_0 + `count`: a post, a send, a timer coming due...; with MWMO_INPUTAVAILABLE, input
/// the queue holds already), or for the timeout (WAIT_TIMEOUT). With MWMO_WAITALL, every object
/// and the input end it (WAIT_OBJECT_0); with MWMO_ALERTABLE, the thread's user APCs run and end
/// it (WAIT_IO_COMPLETION). WAIT_FAILED with the last error for a handle that names nothing it can
/// wait on, for 64 handles or more and for a flag it does not know (ERROR_INVALID_PARAMETER). The
/// messages sent meanwhile are not delivered: the caller's read does it.
///
/// # Safety
///
/// The caller's handles, `count` of them.
#[unsafe(export_name = "f2k_export_MsgWaitForMultipleObjectsEx")]
pub unsafe extern "system" fn msg_wait_for_multiple_objects_ex(
    count: u32,
    handles: *const u32,
    milliseconds: u32,
    wake_mask: u32,
    flags: u32,
) -> u32 {
    if flags & !MWMO_VALID != 0 {
        return failed(rtl::winerror::ERROR_INVALID_PARAMETER).unwrap_or(WAIT_FAILED);
    }
    msg_wait(count, handles, milliseconds, wake_mask, flags)
}

/// The MsgWaitForMultipleObjects calls' core: the kernel's wait.
fn msg_wait(count: u32, handles: *const u32, milliseconds: u32, wake_mask: u32, flags: u32) -> u32 {
    let wait = MsgWait {
        count,
        handles: handles as usize as u32,
        timeout: milliseconds,
        wake_mask,
        flags,
    };
    let answer = imports::call_two_param(&raw const wait as usize as u32, 0, TWO_PARAM_MSG_WAIT);
    failed_with(answer, imports::dos_error).unwrap_or(WAIT_FAILED)
}

/// WaitMessage: the calling thread waits until something comes to its queue that no read has
/// looked for since (a message PeekMessage saw and left does not count; a timer coming due, a
/// post, a send do); the messages sent to its windows are delivered then. TRUE.
#[unsafe(export_name = "f2k_export_WaitMessage")]
pub extern "system" fn wait_message() -> u32 {
    if answered(imports::wait_message()).is_none() {
        return 0;
    }
    1
}

/// GetMessageTime: the time of the last message the calling thread's GetMessage or PeekMessage
/// retrieved (PeekMessage's PM_NOREMOVE too; a message sent to it, or its own SendMessage, leaves
/// it), in milliseconds since the boot; 0 before the first.
#[unsafe(export_name = "f2k_export_GetMessageTime")]
pub extern "system" fn get_message_time() -> i32 {
    imports::thread_state(THREAD_STATE_MESSAGE_TIME).unwrap_or(0) as i32
}

/// GetMessagePos: the cursor position of that last message, x in the low word and y in the high
/// word, as MSG's pt holds it.
#[unsafe(export_name = "f2k_export_GetMessagePos")]
pub extern "system" fn get_message_pos() -> u32 {
    imports::thread_state(THREAD_STATE_MESSAGE_POS).unwrap_or(0)
}

/// IsHungAppWindow: whether the window's thread is hung: it has not read its queue for 5 s
/// (HungAppTimeout's default) and its last read found something, where a thread whose last read
/// found its queue empty waits for input (Windows 2000's test, the hung capture's: a thread asleep
/// after a read that found nothing is not hung); never the calling thread's own window. FALSE with
/// 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_IsHungAppWindow")]
pub extern "system" fn is_hung_app_window(window: usize) -> u32 {
    answered(imports::call_one_param(
        window as u32,
        ONE_PARAM_IS_HUNG_APP_WINDOW,
    ))
    .unwrap_or(0)
}

/// RegisterWindowMessageW: the message registered for the name, in 0xC000..=0xFFFF: the one it has
/// already when registered before, in any case, and RegisterClipboardFormat's format of the name
/// (Windows 2000: NtUserRegisterWindowMessage, in the atom table class names share); 0 with
/// ERROR_INVALID_NAME for an empty name, ERROR_INVALID_PARAMETER for none. The kernel reads the
/// name.
#[unsafe(export_name = "f2k_export_RegisterWindowMessageW")]
pub extern "system" fn register_window_message_w(name: *const u16) -> u32 {
    answered(imports::register_window_message(name as usize)).unwrap_or(0)
}

/// RegisterWindowMessageA: RegisterWindowMessageW's message, the name converted from the ANSI
/// code page first.
///
/// # Safety
///
/// `name` is a NUL-terminated string or null, as for the platform's.
#[unsafe(export_name = "f2k_export_RegisterWindowMessageA")]
pub unsafe extern "system" fn register_window_message_a(name: *const u8) -> u32 {
    if name.is_null() {
        return register_window_message_w(core::ptr::null());
    }
    // SAFETY: the caller's string.
    let name = unsafe { InStr::new(name) };
    crate::with_wide_z(name.bytes(), |units| {
        register_window_message_w(units.as_ptr())
    })
    .unwrap_or(0)
}

/// DispatchMessageA: the message handed to its window's procedure (WM_TIMER with a TimerProc to
/// the TimerProc, called with the message's time); the procedure's answer, 0 for a thread message,
/// 0 with 1400 for a window there is none of.
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_DispatchMessageA")]
pub unsafe extern "system" fn dispatch_message_a(msg: *const Msg) -> i32 {
    // SAFETY: the caller's MSG.
    let msg = unsafe { In::new(msg) }.read();
    dispatch(&msg, true)
}

/// DispatchMessageW: DispatchMessageA's, for a wide message.
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_DispatchMessageW")]
pub unsafe extern "system" fn dispatch_message_w(msg: *const Msg) -> i32 {
    // SAFETY: the caller's MSG.
    let msg = unsafe { In::new(msg) }.read();
    dispatch(&msg, false)
}

/// DispatchMessage's core, for a message of the narrow (`ansi`) or wide form.
pub fn dispatch(msg: &Msg, ansi: bool) -> i32 {
    match answered(imports::dispatch_target(msg)) {
        None | Some(0) => 0,
        Some(proc) if msg.message == WM_TIMER && msg.lparam != 0 => {
            imports::call_procedure(proc, msg.hwnd, WM_TIMER, msg.wparam, msg.time as i32)
        }
        Some(proc) => call(proc, Some(ansi), msg),
    }
}

/// TranslateMessage: a key-down message's character posted for its window (WM_CHAR, WM_SYSCHAR
/// for a system key) where the key makes one, through win32k, which reads the calling thread's
/// key state and the keyboard layout; nonzero for every key message, 0 for another.
///
/// # Safety
///
/// The caller's MSG, as for the platform's.
#[unsafe(export_name = "f2k_export_TranslateMessage")]
pub unsafe extern "system" fn translate_message(msg: *const Msg) -> u32 {
    // SAFETY: the caller's MSG.
    let msg = unsafe { In::new(msg) }.read();
    translate(&msg)
}

/// TranslateMessage's core: a key-up has no character (the US layout has no dead keys).
pub fn translate(msg: &Msg) -> u32 {
    match msg.message {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let _ = imports::translate_message(msg);
            1
        }
        WM_KEYUP | WM_SYSKEYUP => 1,
        _ => 0,
    }
}

/// SetTimer: a timer of the window (NULL: a thread timer, its id made) set to come due every
/// `elapse` milliseconds, its WM_TIMER handed to `func` when there is one; the timer's id, or 0
/// with the last error (1400 for a handle naming no window).
#[unsafe(export_name = "f2k_export_SetTimer")]
pub extern "system" fn set_timer(window: usize, id: u32, elapse: u32, func: usize) -> u32 {
    answered(imports::set_timer(window, id, elapse, func)).unwrap_or(0)
}

/// KillTimer: the window's timer `id` (NULL: the thread timer of that id) gone; TRUE, or FALSE
/// with the last error (1400 for a handle naming no window); FALSE with the last error left as it
/// was for a timer there is not, as Windows 2000's (guimsg `killtimer`).
#[unsafe(export_name = "f2k_export_KillTimer")]
pub extern "system" fn kill_timer(window: usize, id: u32) -> u32 {
    match imports::kill_timer(window, id) {
        Err(status) if status.0 == rtl::status::STATUS_UNSUCCESSFUL => 0,
        answer => answered(answer).is_some() as u32,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    //! The message loop's tests, and the helpers [`crate::send`]'s, [`crate::defwindow`]'s and
    //! [`crate::defrecords`]' share.

    use core::cell::RefCell;

    use rtl::winerror::ERROR_INVALID_THREAD_ID;

    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::imports::host::{procedure, wm, LAST_ERROR, THREAD_ID};
    use crate::window::create_window_ex_a;

    pub(crate) const UNSET: u32 = 0xF2F2_F2F2;

    std::thread_local! {
        pub(crate) static SEEN: RefCell<std::vec::Vec<(u32, u32, u32, i32)>> = const { RefCell::new(std::vec::Vec::new()) };
    }

    pub(crate) fn recorder(window: u32, message: u32, wparam: u32, lparam: i32) -> i32 {
        SEEN.with(|seen| seen.borrow_mut().push((window, message, wparam, lparam)));
        def_window_proc_a(window as usize, message, wparam, lparam)
    }

    pub(crate) fn seen() -> std::vec::Vec<(u32, u32, u32, i32)> {
        SEEN.with(|seen| seen.take())
    }

    pub(crate) fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    pub(crate) fn arm() {
        LAST_ERROR.with(|error| error.set(UNSET));
    }

    /// Every message the stand-ins' queue holds taken out.
    pub(crate) fn drain() {
        let mut msg = Msg::default();
        // SAFETY: the test's own MSG.
        while unsafe { peek_message_w(&mut msg, 0, 0, 0, PM_REMOVE) } != 0 {}
    }

    /// A window of a class of the recorder, its creation's messages seen and forgotten.
    pub(crate) fn window() -> usize {
        let class = WndClass {
            wnd_proc: procedure(recorder) as usize,
            class_name: c"F2KGuimsg".as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the tests' own, and its name.
        let window = unsafe {
            register_class_a(&class);
            create_window_ex_a(
                0,
                c"F2KGuimsg".as_ptr().cast(),
                c"guimsg".as_ptr().cast(),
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
        assert_ne!(window, 0);
        seen();
        window
    }

    fn peek(flags: u32) -> (u32, Msg) {
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        let answer = unsafe { peek_message_a(&mut msg, 0, 0, 0, flags) };
        (answer, msg)
    }

    /// A posted message comes back through GetMessage with its window and parameters; PeekMessage
    /// leaves it with PM_NOREMOVE and takes it with PM_REMOVE, in the order posted; an empty queue
    /// is FALSE with the last error untouched.
    ///
    /// Pins: user32.PostMessageA, user32.GetMessageA, user32.PeekMessageA
    #[test]
    fn posted_messages_come_back_in_order() {
        let window = window();
        arm();
        assert_eq!(post_message_a(window, WM_USER + 1, 11, 22), 1);
        assert_eq!(post_message_a(window, WM_USER + 2, 2, 0), 1);
        let (answer, msg) = peek(PM_NOREMOVE);
        assert_eq!((answer, msg.message, msg.wparam), (1, WM_USER + 1, 11));
        let (_, msg) = peek(PM_REMOVE);
        assert_eq!(msg.message, WM_USER + 1);
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        assert_eq!(unsafe { get_message_a(&mut msg, 0, 0, 0) }, 1);
        assert_eq!(
            (msg.hwnd as usize, msg.message, msg.wparam),
            (window, WM_USER + 2, 2)
        );
        assert_eq!(peek(PM_REMOVE).0, 0);
        assert_eq!(last_error(), UNSET);
        assert_eq!(post_message_a(0x7FFF_FFFC, WM_USER, 0, 0), 0);
        assert_eq!(last_error(), 1400);
    }

    /// The wide forms of the reads, the posts and DispatchMessage are the narrow forms' calls.
    ///
    /// Pins: user32.PostMessageW, user32.PostThreadMessageW, user32.PeekMessageW,
    /// user32.GetMessageW, user32.DispatchMessageW
    #[test]
    fn the_wide_forms_are_the_same_calls() {
        let window = window();
        assert_eq!(post_message_w(window, WM_USER + 4, 4, 5), 1);
        let me = THREAD_ID.with(|id| id.get());
        assert_eq!(post_thread_message_w(me, WM_USER + 8, 0, 0), 1);
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        assert_eq!(unsafe { peek_message_w(&mut msg, 0, 0, 0, PM_REMOVE) }, 1);
        assert_eq!((msg.message, msg.wparam, msg.lparam), (WM_USER + 4, 4, 5));
        // SAFETY: as above.
        assert_eq!(unsafe { dispatch_message_w(&msg) }, 0);
        assert_eq!(seen(), [(window as u32, WM_USER + 4, 4, 5)]);
        // SAFETY: as above.
        assert_eq!(unsafe { get_message_w(&mut msg, 0, 0, 0) }, 1);
        assert_eq!((msg.hwnd, msg.message), (0, WM_USER + 8));
        // SAFETY: as above.
        assert_eq!(unsafe { peek_message_w(&mut msg, 0, 0, 0, PM_REMOVE) }, 0);
    }

    /// A character message's character is wide in the queue: PostMessageA's 0x80 (code page
    /// 1252's euro) reads back as U+20AC through PeekMessageW and as 0x80 through GetMessageA and
    /// PeekMessageA; DispatchMessageW's U+20AC and DispatchMessageA's 0x80 reach the narrow
    /// procedure as 0x80, as SendMessageW's and SendMessageA's do; another message's wParam is
    /// left as it is.
    ///
    /// Pins: user32.PostMessageA, user32.PostThreadMessageA, user32.GetMessageA,
    /// user32.PeekMessageA, user32.PeekMessageW, user32.DispatchMessageA, user32.DispatchMessageW,
    /// user32.SendMessageA, user32.SendMessageW
    #[test]
    fn characters_are_wide_in_the_queue() {
        let window = window();
        assert_eq!(post_message_a(window, WM_CHAR, 0x80, 1), 1);
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        assert_eq!(unsafe { peek_message_w(&mut msg, 0, 0, 0, PM_NOREMOVE) }, 1);
        assert_eq!((msg.message, msg.wparam), (WM_CHAR, 0x20AC));
        assert_eq!(peek(PM_NOREMOVE).1.wparam, 0x80);
        // SAFETY: as above.
        assert_eq!(unsafe { get_message_a(&mut msg, 0, 0, 0) }, 1);
        assert_eq!((msg.message, msg.wparam), (WM_CHAR, 0x80));
        // SAFETY: as above.
        unsafe { dispatch_message_a(&msg) };
        let wide = Msg {
            wparam: 0x20AC,
            ..msg
        };
        // SAFETY: as above.
        unsafe { dispatch_message_w(&wide) };
        send_message_w(window, WM_SYSCHAR, 0x20AC, 0);
        send_message_a(window, WM_SYSCHAR, 0x80, 0);
        send_message_w(window, WM_USER, 0x20AC, 0);
        let w = window as u32;
        assert_eq!(
            seen(),
            [
                (w, WM_CHAR, 0x80, 1),
                (w, WM_CHAR, 0x80, 1),
                (w, WM_SYSCHAR, 0x80, 0),
                (w, WM_SYSCHAR, 0x80, 0),
                (w, WM_USER, 0x20AC, 0),
            ]
        );
        let me = THREAD_ID.with(|id| id.get());
        assert_eq!(post_thread_message_a(me, WM_DEADCHAR, 0x80, 0), 1);
        // SAFETY: as above.
        assert_eq!(unsafe { get_message_w(&mut msg, 0, 0, 0) }, 1);
        assert_eq!((msg.message, msg.wparam), (WM_DEADCHAR, 0x20AC));
    }

    /// PostQuitMessage: GetMessage answers FALSE with WM_QUIT and the exit code.
    ///
    /// Pins: user32.PostQuitMessage, user32.GetMessageA
    #[test]
    fn the_quit_message_ends_the_loop() {
        post_quit_message(7);
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        assert_eq!(unsafe { get_message_a(&mut msg, 0, 0, 0) }, 0);
        assert_eq!((msg.message, msg.wparam), (WM_QUIT, 7));
    }

    /// A sent message met by a read is delivered first, its answer handed back, and the read goes
    /// on to the posted message.
    ///
    /// Pins: user32.GetMessageA
    #[test]
    fn reads_deliver_sent_messages_first() {
        let window = window();
        post_message_a(window, WM_USER + 3, 0, 0);
        wm(|wm| {
            wm.sent.push_back(crate::imports::host::HostSent {
                hwnd: window as u32,
                message: WM_USER + 9,
                wparam: 1,
                lparam: 2,
                proc: wm.windows.last().unwrap().proc,
            })
        });
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        assert_eq!(unsafe { get_message_a(&mut msg, 0, 0, 0) }, 1);
        assert_eq!(msg.message, WM_USER + 3);
        assert_eq!(seen(), [(window as u32, WM_USER + 9, 1, 2)]);
        assert_eq!(wm(|wm| wm.answers.last().copied()), Some((WM_USER + 9, 0)));
    }

    /// TranslateMessage answers 0 for another message and posts nothing; DispatchMessage hands the
    /// message to the window's procedure, a thread message to none.
    ///
    /// Pins: user32.TranslateMessage, user32.DispatchMessageA
    #[test]
    fn dispatch_calls_the_procedure() {
        let window = window();
        let msg = Msg {
            hwnd: window as u32,
            message: WM_USER + 5,
            wparam: 33,
            lparam: 44,
            ..Msg::default()
        };
        // SAFETY: the tests' own MSG.
        unsafe {
            assert_eq!(translate_message(&msg), 0);
            assert_eq!(dispatch_message_a(&msg), 0);
        }
        assert_eq!(seen(), [(window as u32, WM_USER + 5, 33, 44)]);
        let thread = Msg {
            message: WM_USER,
            ..Msg::default()
        };
        // SAFETY: as above.
        assert_eq!(unsafe { dispatch_message_a(&thread) }, 0);
        assert!(seen().is_empty());
        let key = Msg {
            hwnd: window as u32,
            message: WM_KEYDOWN,
            wparam: 0x41,
            ..Msg::default()
        };
        // SAFETY: as above.
        assert_eq!(unsafe { translate_message(&key) }, 1);
        let handed = crate::imports::host::CHARACTERS.with(|seen| seen.borrow().clone());
        assert_eq!(
            handed,
            [key],
            "the key-down goes to win32k, which posts its character"
        );
        let up = Msg {
            message: WM_KEYUP,
            ..key
        };
        // SAFETY: as above.
        assert_eq!(unsafe { translate_message(&up) }, 1);
        assert_eq!(
            crate::imports::host::CHARACTERS.with(|seen| seen.borrow().len()),
            1,
            "a key-up makes no character"
        );
    }

    /// guimsg `msgwait`: a flag MsgWaitForMultipleObjectsEx does not know fails it with
    /// ERROR_INVALID_PARAMETER, no service called.
    ///
    /// Pins: user32.MsgWaitForMultipleObjectsEx
    #[test]
    fn a_message_wait_with_an_unknown_flag_is_refused() {
        let services = crate::imports::host::SERVICES.with(|count| count.get());
        arm();
        // SAFETY: no handles are read.
        let answer =
            unsafe { msg_wait_for_multiple_objects_ex(0, core::ptr::null(), 0, 0xFF, 0x10) };
        assert_eq!(answer, WAIT_FAILED);
        assert_eq!(last_error(), rtl::winerror::ERROR_INVALID_PARAMETER);
        assert_eq!(
            crate::imports::host::SERVICES.with(|count| count.get()),
            services
        );
    }

    /// guimsg `quota`: a post a full queue refuses fails with the last error as it was; another
    /// refusal sets its error.
    ///
    /// Pins: user32.PostMessageW
    #[test]
    fn a_full_queue_leaves_the_last_error() {
        arm();
        let full = Err(NtStatus::from_win32(ERROR_NOT_ENOUGH_QUOTA));
        assert_eq!(posted(full, window_error), 0);
        assert_eq!(last_error(), UNSET);
        let gone = Err(NtStatus(rtl::status::STATUS_INVALID_HANDLE));
        assert_eq!(posted(gone, window_error), 0);
        assert_eq!(last_error(), 1400);
        assert_eq!(posted(Ok(()), window_error), 1);
    }

    /// PostThreadMessage to the calling thread is a thread message; another id is 1444.
    ///
    /// Pins: user32.PostThreadMessageA
    #[test]
    fn thread_messages() {
        let me = THREAD_ID.with(|id| id.get());
        assert_eq!(post_thread_message_a(me, WM_USER + 7, 1, 2), 1);
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        assert_eq!(unsafe { get_message_a(&mut msg, 0, 0, 0) }, 1);
        assert_eq!(
            (msg.hwnd, msg.message, msg.wparam, msg.lparam),
            (0, WM_USER + 7, 1, 2)
        );
        assert_eq!(post_thread_message_a(me + 4, WM_USER, 0, 0), 0);
        assert_eq!(last_error(), ERROR_INVALID_THREAD_ID);
    }

    /// GetQueueStatus and GetInputState over the stand-ins' queue, and ShowCursor's count from
    /// -1, the last error untouched.
    ///
    /// Pins: user32.GetQueueStatus, user32.GetInputState, user32.ShowCursor, user32.ReplyMessage
    #[test]
    fn the_queue_status_and_the_cursor_count() {
        let window = window();
        drain();
        arm();
        assert_eq!(get_queue_status(QS_ALLINPUT), 0);
        assert_eq!(post_message_w(window, WM_USER, 0, 0), 1);
        assert_eq!(get_queue_status(QS_ALLINPUT), 0x0008_0008);
        assert_eq!(get_input_state(), 0);
        drain();
        assert_eq!(reply_message(5), 0, "no send to reply to");
        assert_eq!(crate::mouse::show_cursor(1), 0);
        assert_eq!(crate::mouse::show_cursor(0), -1);
        assert_eq!(crate::mouse::show_cursor(0), -2);
        assert_eq!(crate::mouse::show_cursor(7), -1);
        assert_eq!(last_error(), UNSET);
    }

    /// RegisterWindowMessage answers one message a name, in either form and any case, the
    /// clipboard format of that name; an empty name is ERROR_INVALID_NAME, none
    /// ERROR_INVALID_PARAMETER (the guimsg capture's).
    ///
    /// Pins: user32.RegisterWindowMessageW, user32.RegisterWindowMessageA
    #[test]
    fn a_registered_message_is_one_a_name() {
        let wide: std::vec::Vec<u16> = "F2KGuimsgRegistered\0".encode_utf16().collect();
        let other: std::vec::Vec<u16> = "f2kguimsgREGISTERED\0".encode_utf16().collect();
        let first = register_window_message_w(wide.as_ptr());
        assert!((0xC000..=0xFFFF).contains(&first));
        assert_eq!(register_window_message_w(other.as_ptr()), first);
        // SAFETY: NUL-terminated strings of the tests' own, and none.
        unsafe {
            assert_eq!(
                register_window_message_a(c"F2KGuimsgRegistered".as_ptr().cast()),
                first
            );
            assert_ne!(
                register_window_message_a(c"F2KGuimsgOther".as_ptr().cast()),
                first
            );
            arm();
            assert_eq!(register_window_message_a(c"".as_ptr().cast()), 0);
            assert_eq!(last_error(), 123);
            assert_eq!(register_window_message_a(core::ptr::null()), 0);
            assert_eq!(last_error(), 87);
        }
        assert_eq!(
            crate::clipboard::register_clipboard_format_w(wide.as_ptr()),
            first
        );
    }

    /// GetMessageTime and GetMessagePos answer the last message a read retrieved; WaitMessage
    /// returns when something is new to the queue.
    ///
    /// Pins: user32.GetMessageTime, user32.GetMessagePos, user32.WaitMessage
    #[test]
    fn the_last_message_s_time_and_place() {
        let window = window();
        post_message_a(window, WM_USER + 30, 1, 0);
        assert_eq!(wait_message(), 1);
        let (answer, msg) = peek(PM_NOREMOVE);
        assert_eq!(answer, 1);
        assert_eq!(get_message_time(), msg.time as i32);
        assert_eq!(
            get_message_pos(),
            (msg.pt.x as u16 as u32) | ((msg.pt.y as u16 as u32) << 16)
        );
        peek(PM_REMOVE);
    }
}
