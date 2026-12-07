//! The impersonation calls: ImpersonateSelf, RevertToSelf, SetThreadToken,
//! ImpersonateAnonymousToken, ImpersonateLoggedOnUser and ImpersonateNamedPipeClient, as a
//! program that asks to run as another principal makes them.
//!
//! The thread's impersonation token is the kernel's to hold: ImpersonateSelf duplicates the
//! process token as an impersonation token at the level asked and assigns it to the caller's
//! thread (NtSetInformationThread's ThreadImpersonationToken), RevertToSelf and SetThreadToken's
//! null token assign a null one (the impersonation stops), and SetThreadToken with a token
//! assigns that. NtOpenThreadToken then opens the impersonation token while the thread has one
//! and answers STATUS_NO_TOKEN while it has none. ImpersonateLoggedOnUser answers TRUE after
//! the token's type is read (the thread already runs as the logged-on user). The forms that
//! would attach a token to a thread from a pipe's client or the system's anonymous token —
//! ImpersonateAnonymousToken, ImpersonateNamedPipeClient — answer FALSE with
//! ERROR_NOT_SUPPORTED. A BOOL call's failure sets the last error and returns FALSE; a success
//! leaves the last error untouched.

use rtl::nt::access::{TOKEN_DUPLICATE, TOKEN_IMPERSONATE};
use rtl::status::NtStatus;
use rtl::winerror::{ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED};

use crate::accesscheck::services;
use crate::imports::{self as nt};
use crate::token::failed;

/// GetCurrentProcess's and GetCurrentThread's pseudo-handles.
const CURRENT_PROCESS: u32 = 0xFFFF_FFFF;
const CURRENT_THREAD: u32 = 0xFFFF_FFFE;

/// TokenType, the information class the logged-on-user call reads.
const TOKEN_TYPE_CLASS: u32 = 8;

/// ThreadImpersonationToken, the NtSetInformationThread class that assigns a thread's
/// impersonation token (a null handle stops the impersonation).
const THREAD_IMPERSONATION_TOKEN_CLASS: u32 = 5;

/// TokenImpersonation, the type ImpersonateSelf's duplicate takes.
const TOKEN_IMPERSONATION: u32 = 2;

/// The impersonation levels the public enum carries (SecurityAnonymous through
/// SecurityDelegation).
const MAX_IMPERSONATION_LEVEL: u32 = 3;

/// A BOOL call's failure: the last error set, FALSE.
fn false_with(error: u32) -> u32 {
    nt::set_last_error(error);
    0
}

/// A BOOL call over a service's status: TRUE with the last error untouched on success, FALSE
/// with the status's Win32 error on failure.
fn bool_of(status: Result<(), NtStatus>) -> u32 {
    match status {
        Ok(()) => 1,
        Err(status) => failed(status),
    }
}

/// ImpersonateSelf's work: the caller's thread given an impersonation token — a duplicate of
/// its own process's token at `level` — through ThreadImpersonationToken.
fn impersonate_self_work(level: u32) -> Result<(), NtStatus> {
    let process_token = nt::open_own_process_token(CURRENT_PROCESS, TOKEN_DUPLICATE)?;
    let assigned =
        nt::duplicate_own_token(process_token, TOKEN_IMPERSONATE, level, TOKEN_IMPERSONATION)
            .and_then(|copy| {
                let set = nt::set_own_information_thread(
                    CURRENT_THREAD,
                    THREAD_IMPERSONATION_TOKEN_CLASS,
                    copy,
                );
                let _ = nt::close(copy);
                set
            });
    let _ = nt::close(process_token);
    assigned
}

/// ImpersonateSelf: the caller's thread given an impersonation token of its own process at the
/// level. A valid level succeeds — the thread's impersonation token is a duplicate of the
/// process's at the level — and the last error is untouched; a level outside the public enum
/// fails ERROR_INVALID_PARAMETER.
///
/// # Safety
///
/// The argument is the caller's, as the export's kinds say.
#[unsafe(export_name = "f2k_export_ImpersonateSelf")]
pub unsafe extern "system" fn impersonate_self(impersonation_level: u32) -> u32 {
    if impersonation_level > MAX_IMPERSONATION_LEVEL {
        return false_with(ERROR_INVALID_PARAMETER);
    }
    bool_of(impersonate_self_work(impersonation_level))
}

/// RevertToSelf: the thread's impersonation stopped — a null impersonation token assigned. TRUE
/// with the last error untouched, or FALSE with the service's error.
///
/// # Safety
///
/// No arguments.
#[unsafe(export_name = "f2k_export_RevertToSelf")]
pub unsafe extern "system" fn revert_to_self() -> u32 {
    bool_of(nt::set_own_information_thread(
        CURRENT_THREAD,
        THREAD_IMPERSONATION_TOKEN_CLASS,
        0,
    ))
}

/// SetThreadToken: the token assigned to the thread (the caller's when `thread` is null); a null
/// token stops the impersonation. TRUE with the last error untouched, or FALSE with the
/// service's error.
///
/// # Safety
///
/// `thread` is null or the caller's place for a thread handle.
#[unsafe(export_name = "f2k_export_SetThreadToken")]
pub unsafe extern "system" fn set_thread_token(thread: *const u32, token: u32) -> u32 {
    let target = if thread.is_null() {
        CURRENT_THREAD
    } else {
        // SAFETY: the caller's place for the thread handle, read once.
        unsafe { *thread }
    };
    bool_of(nt::set_own_information_thread(
        target,
        THREAD_IMPERSONATION_TOKEN_CLASS,
        token,
    ))
}

/// ImpersonateAnonymousToken: the thread given the system's anonymous token. F2K has no
/// anonymous token to give: FALSE with ERROR_NOT_SUPPORTED.
///
/// # Safety
///
/// The argument is the caller's, as the export's kinds say.
#[unsafe(export_name = "f2k_export_ImpersonateAnonymousToken")]
pub unsafe extern "system" fn impersonate_anonymous_token(_thread_handle: u32) -> u32 {
    false_with(ERROR_NOT_SUPPORTED)
}

/// ImpersonateLoggedOnUser: the thread given the token's user. The token's type is read first (a
/// handle the service cannot read fails with its error); the process token is the logged-on
/// user's, so the call succeeds and the last error is untouched.
///
/// # Safety
///
/// The argument is the caller's, as the export's kinds say.
#[unsafe(export_name = "f2k_export_ImpersonateLoggedOnUser")]
pub unsafe extern "system" fn impersonate_logged_on_user(token: u32) -> u32 {
    let mut kind = [0u8; 4];
    let answer = services::query_information_token(token, TOKEN_TYPE_CLASS, &mut kind);
    if !answer.status.is_success() {
        return failed(answer.status);
    }
    1
}

/// ImpersonateNamedPipeClient: the server thread of a named pipe given the client's token. F2K's
/// pipes carry no client to impersonate: FALSE with ERROR_NOT_SUPPORTED.
///
/// # Safety
///
/// The argument is the caller's, as the export's kinds say.
#[unsafe(export_name = "f2k_export_ImpersonateNamedPipeClient")]
pub unsafe extern "system" fn impersonate_named_pipe_client(_named_pipe: u32) -> u32 {
    false_with(ERROR_NOT_SUPPORTED)
}

#[cfg(test)]
mod tests {
    use rtl::status::STATUS_INVALID_HANDLE;

    use super::*;
    use crate::accesscheck::host::TOKEN_REPLY;
    use crate::imports::host::{TOKEN, TOKEN_CALLS, TOKEN_STATUS};
    use crate::testkit::{arm, last_error};

    /// The token services' calls cleared, and success armed.
    fn clear_calls() {
        TOKEN_CALLS.with(|calls| calls.borrow_mut().clear());
        TOKEN_STATUS.with(|status| status.set(0));
    }

    /// ImpersonateSelf answers TRUE for each public level with the last error untouched, after
    /// opening the process token, duplicating it as an impersonation token and assigning it to
    /// the current thread; FALSE with ERROR_INVALID_PARAMETER for a level outside the enum.
    #[test]
    fn impersonate_self_answers_per_level() {
        for level in 0..=3 {
            clear_calls();
            arm();
            assert_eq!(
                (unsafe { impersonate_self(level) }, last_error()),
                (1, 0xF2F2),
                "{level}"
            );
            let calls = TOKEN_CALLS.with(|calls| calls.borrow().clone());
            assert_eq!(
                calls,
                [
                    ("NtOpenProcessToken", CURRENT_PROCESS, TOKEN_DUPLICATE),
                    ("NtDuplicateToken", TOKEN, TOKEN_IMPERSONATE),
                    (
                        "NtSetInformationThread",
                        CURRENT_THREAD,
                        THREAD_IMPERSONATION_TOKEN_CLASS
                    ),
                ],
                "{level}"
            );
        }
        arm();
        assert_eq!(
            (unsafe { impersonate_self(4) }, last_error()),
            (0, ERROR_INVALID_PARAMETER)
        );
    }

    /// ImpersonateSelf's failure at any step answers FALSE with the status's Win32 error.
    #[test]
    fn impersonate_self_maps_a_service_failure() {
        clear_calls();
        TOKEN_STATUS.with(|status| status.set(STATUS_INVALID_HANDLE));
        arm();
        assert_eq!(
            (unsafe { impersonate_self(2) }, last_error()),
            (0, 6),
            "the process token's open fails"
        );
        TOKEN_STATUS.with(|status| status.set(0));
    }

    /// RevertToSelf assigns a null impersonation token to the current thread: TRUE with the last
    /// error untouched, FALSE with the service's error.
    #[test]
    fn revert_to_self_answers_true() {
        clear_calls();
        arm();
        assert_eq!((unsafe { revert_to_self() }, last_error()), (1, 0xF2F2));
        assert_eq!(
            TOKEN_CALLS.with(|calls| calls.borrow().clone()),
            [(
                "NtSetInformationThread",
                CURRENT_THREAD,
                THREAD_IMPERSONATION_TOKEN_CLASS
            )]
        );
        TOKEN_STATUS.with(|status| status.set(STATUS_INVALID_HANDLE));
        arm();
        assert_eq!((unsafe { revert_to_self() }, last_error()), (0, 6));
        TOKEN_STATUS.with(|status| status.set(0));
    }

    /// SetThreadToken assigns the token to the thread named (the caller's when the pointer is
    /// null), a null token stopping the impersonation: TRUE with the last error untouched,
    /// FALSE with the service's error.
    #[test]
    fn set_thread_token_assigns_to_the_thread_named() {
        let thread = 0xFFFF_FFFEu32;
        clear_calls();
        arm();
        assert_eq!(
            (
                unsafe { set_thread_token(core::ptr::null(), 0) },
                last_error()
            ),
            (1, 0xF2F2)
        );
        assert_eq!(
            TOKEN_CALLS.with(|calls| calls.borrow().clone()),
            [(
                "NtSetInformationThread",
                CURRENT_THREAD,
                THREAD_IMPERSONATION_TOKEN_CLASS
            )]
        );
        clear_calls();
        arm();
        assert_eq!(
            (unsafe { set_thread_token(&thread, 0) }, last_error()),
            (1, 0xF2F2)
        );
        assert_eq!(
            TOKEN_CALLS.with(|calls| calls.borrow().clone()),
            [(
                "NtSetInformationThread",
                thread,
                THREAD_IMPERSONATION_TOKEN_CLASS
            )]
        );
        TOKEN_STATUS.with(|status| status.set(STATUS_INVALID_HANDLE));
        arm();
        assert_eq!(
            (
                unsafe { set_thread_token(core::ptr::null(), TOKEN) },
                last_error()
            ),
            (0, 6)
        );
        TOKEN_STATUS.with(|status| status.set(0));
    }

    /// ImpersonateAnonymousToken and ImpersonateNamedPipeClient answer FALSE with
    /// ERROR_NOT_SUPPORTED (F2K attaches no token to a thread from a pipe's client or the
    /// system's anonymous token).
    #[test]
    fn the_attaching_forms_answer_not_supported() {
        arm();
        assert_eq!(
            (
                unsafe { impersonate_anonymous_token(0xFFFF_FFFE) },
                last_error()
            ),
            (0, ERROR_NOT_SUPPORTED)
        );
        arm();
        assert_eq!(
            (unsafe { impersonate_named_pipe_client(0x60) }, last_error()),
            (0, ERROR_NOT_SUPPORTED)
        );
    }

    /// ImpersonateLoggedOnUser reads the token's type through the served query: a token the
    /// service can read answers TRUE with the last error untouched, one it cannot FALSE with
    /// the status's error.
    #[test]
    fn impersonate_logged_on_user_reads_the_token_type() {
        TOKEN_REPLY.with(|reply| *reply.borrow_mut() = Ok(vec![2, 0, 0, 0]));
        arm();
        assert_eq!(
            (unsafe { impersonate_logged_on_user(TOKEN) }, last_error()),
            (1, 0xF2F2)
        );
        TOKEN_REPLY.with(|reply| *reply.borrow_mut() = Err(STATUS_INVALID_HANDLE));
        arm();
        assert_eq!(
            (unsafe { impersonate_logged_on_user(0x1234) }, last_error()),
            (0, 6)
        );
        TOKEN_REPLY.with(|reply| *reply.borrow_mut() = Err(0xC000_000F));
    }
}
