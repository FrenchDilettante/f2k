//! GetMessageExtraInfo, SetMessageExtraInfo and WaitForInputIdle: the message group's calls that
//! answer or set state rather than act on the queue — the extra information of the last message
//! the calling thread read, and a process's input idle (which F2K does not wait out yet, so the
//! call only checks the handle).

use rtl::user::*;

use crate::imports;
use crate::message::WAIT_FAILED;

/// GetMessageExtraInfo: the extra information of the last message the calling thread's GetMessage
/// or PeekMessage retrieved (PeekMessage's PM_NOREMOVE too; a sent message leaves it): an input
/// event's, as SendInput gave it; 0 for a post or a made one; 0 before the first.
#[unsafe(export_name = "f2k_export_GetMessageExtraInfo")]
pub extern "system" fn get_message_extra_info() -> u32 {
    imports::thread_state(THREAD_STATE_EXTRA_INFO).unwrap_or(0)
}

/// SetMessageExtraInfo: the calling thread's extra information set to `extra_info`; the previous
/// one answered (0 before the first). A read of a posted or an input message overwrites it with
/// the message's own; a sent message leaves it.
#[unsafe(export_name = "f2k_export_SetMessageExtraInfo")]
pub extern "system" fn set_message_extra_info(extra_info: u32) -> u32 {
    imports::call_one_param(extra_info, ONE_PARAM_SET_MESSAGE_EXTRA_INFO).unwrap_or(0)
}

/// WaitForInputIdle: WAIT_FAILED, as Windows 2000's answers for a process it cannot wait on, with
/// the last error left as it was; ERROR_INVALID_HANDLE for a handle naming no process.
#[unsafe(export_name = "f2k_export_WaitForInputIdle")]
pub extern "system" fn wait_for_input_idle(process: usize, milliseconds: u32) -> u32 {
    if let Err(status) = imports::wait_for_input_idle(process, milliseconds) {
        imports::set_last_error(imports::dos_error(status));
    }
    WAIT_FAILED
}

#[cfg(test)]
mod tests {
    use rtl::user::*;

    use super::*;
    use crate::imports::host::{add_process, wm};
    use crate::message::tests::{arm, last_error, window, UNSET};
    use crate::message::{get_message_w, peek_message_w, post_message_w, send_message_w};

    /// GetMessageExtraInfo answers the last message read's extra information (an input event's,
    /// 0 for a posted one, 0 before the first); WaitForInputIdle answers WAIT_FAILED, the last
    /// error left as it was for a process there is, ERROR_INVALID_HANDLE for none.
    /// Pins: user32.GetMessageExtraInfo, user32.WaitForInputIdle
    #[test]
    fn the_extra_info_of_the_last_message_read() {
        let window = window();
        arm();
        assert_eq!(get_message_extra_info(), 0, "before the first read");
        let input = Msg {
            hwnd: window as u32,
            message: WM_USER,
            ..Msg::default()
        };
        wm(|wm| wm.post(input, 0x5A5A_0001));
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        assert_eq!(unsafe { peek_message_w(&mut msg, 0, 0, 0, PM_REMOVE) }, 1);
        assert_eq!(get_message_extra_info(), 0x5A5A_0001);
        assert_eq!(post_message_w(window, WM_USER + 1, 0, 0), 1);
        // SAFETY: as above.
        assert_eq!(unsafe { get_message_w(&mut msg, 0, 0, 0) }, 1);
        assert_eq!(
            get_message_extra_info(),
            0,
            "a posted message's read resets it"
        );
        add_process(0x40);
        arm();
        assert_eq!(wait_for_input_idle(0x40, 100), WAIT_FAILED);
        assert_eq!(last_error(), UNSET, "the last error left as it was");
        assert_eq!(wait_for_input_idle(0x44, 0), WAIT_FAILED);
        assert_eq!(last_error(), 6, "ERROR_INVALID_HANDLE for no process");
    }

    /// SetMessageExtraInfo stores the calling thread's extra information and answers the previous
    /// one (0 before the first); GetMessageExtraInfo then reports it, until a read of a posted
    /// message resets it to 0, while a sent message leaves it (the msgwait capture's extra
    /// block). Pins: user32.SetMessageExtraInfo
    #[test]
    fn set_message_extra_info_answers_the_previous_one() {
        let window = window();
        arm();
        assert_eq!(get_message_extra_info(), 0, "at the start");
        assert_eq!(set_message_extra_info(0x1234), 0, "the previous value");
        assert_eq!(set_message_extra_info(0x5678), 0x1234);
        assert_eq!(get_message_extra_info(), 0x5678);
        assert_eq!(post_message_w(window, WM_USER, 1, 0), 1);
        let mut msg = Msg::default();
        // SAFETY: the tests' own MSG.
        assert_eq!(unsafe { get_message_w(&mut msg, 0, 0, 0) }, 1);
        assert_eq!(
            get_message_extra_info(),
            0,
            "a posted message's read resets it"
        );
        assert_eq!(set_message_extra_info(0x9ABC), 0);
        send_message_w(window, WM_USER, 2, 0);
        assert_eq!(get_message_extra_info(), 0x9ABC, "a sent message leaves it");
        assert_eq!(set_message_extra_info(0), 0x9ABC);
    }
}
