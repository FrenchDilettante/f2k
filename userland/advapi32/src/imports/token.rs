//! The token and thread services' wrappers over the seam (`super::raw`): NtClose,
//! NtOpenProcessToken, NtAdjustPrivilegesToken, NtQueryInformationToken, NtDuplicateToken and
//! NtSetInformationThread — each wrapped once in a safe function, a service's failure an `Err`
//! of its status, as the rest of this module wraps the others.

use rtl::status::{checked, written, NtStatus};

use super::{answered, raw, Answer, ObjectAttributes, Passed};

/// NtClose: `handle` closed.
pub fn close(handle: u32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtClose(handle) })
}

/// NtOpenProcessToken: a handle to the token of the process `process` names, opened with
/// `access`, written to the caller's `token`.
pub fn open_process_token(process: u32, access: u32, token: Passed) -> Result<(), NtStatus> {
    // SAFETY: the one place the service writes is the caller's, which it probes.
    checked(unsafe { raw::NtOpenProcessToken(process, access, token.0 as *mut u32) })
}

/// NtAdjustPrivilegesToken: the token's privileges adjusted as the caller's `new_state` says (or
/// all disabled), what changed reported in its `previous_state` of `length` bytes and its size in
/// `return_length`: the service's status, a success among several (STATUS_NOT_ALL_ASSIGNED).
pub fn adjust_privileges_token(
    token: u32,
    disable_all: bool,
    new_state: Passed,
    length: u32,
    previous_state: Passed,
    return_length: Passed,
) -> NtStatus {
    // SAFETY: the service reads and writes only the caller's memory handed through, which it
    // probes.
    NtStatus(unsafe {
        raw::NtAdjustPrivilegesToken(
            token,
            u8::from(disable_all),
            new_state.0 as *const u8,
            length,
            previous_state.0 as *mut u8,
            return_length.0 as *mut u32,
        )
    })
}

/// NtQueryInformationToken: the token's information of `class` into the caller's `information`
/// of `length` bytes, its size into `return_length`.
pub fn query_information_token(
    token: u32,
    class: u32,
    information: Passed,
    length: u32,
    return_length: Passed,
) -> Result<(), NtStatus> {
    // SAFETY: the service writes only the caller's memory handed through, which it probes.
    checked(unsafe {
        raw::NtQueryInformationToken(
            token,
            class,
            information.0 as *mut u8,
            length,
            return_length.0 as *mut u32,
        )
    })
}

/// NtOpenProcessToken for advapi32's own use: a handle to the token of the process `process`
/// names, opened with `access`.
pub fn open_own_process_token(process: u32, access: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|token| unsafe { raw::NtOpenProcessToken(process, access, token) })
}

/// NtQueryInformationToken for advapi32's own use: the token's information of `class` into
/// `information` (see [`Answer`]: a buffer too small is STATUS_BUFFER_TOO_SMALL, the size the
/// answer takes its length).
pub fn query_token(token: u32, class: u32, information: &mut [u8]) -> Answer {
    // SAFETY: the service writes at most the buffer's length into it, and the length into the
    // local.
    answered(information, |at, len, out| unsafe {
        raw::NtQueryInformationToken(token, class, at, len, out)
    })
}

/// SECURITY_QUALITY_OF_SERVICE: its size, the impersonation level, the context tracking (static,
/// 0) and whether only the enabled parts are effective.
#[repr(C)]
struct QualityOfService {
    length: u32,
    level: u32,
    tracking: u8,
    effective_only: u8,
}

/// NtDuplicateToken: a copy of `token` of type `kind` (an impersonation token at `level`, static
/// tracking, not effective only), opened with `access`, its handle written to the caller's
/// `duplicate`.
pub fn duplicate_token(
    token: u32,
    access: u32,
    level: u32,
    kind: u32,
    duplicate: Passed,
) -> Result<(), NtStatus> {
    let quality = QualityOfService {
        length: 12,
        level,
        tracking: 0,
        effective_only: 0,
    };
    let attributes = ObjectAttributes {
        length: core::mem::size_of::<ObjectAttributes>() as u32,
        root_directory: 0,
        object_name: core::ptr::null(),
        attributes: 0,
        security_descriptor: core::ptr::null(),
        security_quality_of_service: (&raw const quality).cast(),
    };
    // SAFETY: the attributes and their quality of service live across the call; the one place
    // the service writes is the caller's, which it probes.
    checked(unsafe {
        raw::NtDuplicateToken(
            token,
            access,
            &raw const attributes,
            0,
            kind,
            duplicate.0 as *mut u32,
        )
    })
}

/// NtDuplicateToken for advapi32's own use: a copy of `token` of type `kind` (an impersonation
/// token at `level`, static tracking, not effective only), opened with `access`, its handle
/// returned.
pub fn duplicate_own_token(
    token: u32,
    access: u32,
    level: u32,
    kind: u32,
) -> Result<u32, NtStatus> {
    let quality = QualityOfService {
        length: 12,
        level,
        tracking: 0,
        effective_only: 0,
    };
    let attributes = ObjectAttributes {
        length: core::mem::size_of::<ObjectAttributes>() as u32,
        root_directory: 0,
        object_name: core::ptr::null(),
        attributes: 0,
        security_descriptor: core::ptr::null(),
        security_quality_of_service: (&raw const quality).cast(),
    };
    // SAFETY: the attributes and their quality of service live across the call; the one place
    // the service writes is the local.
    written(|duplicate| unsafe {
        raw::NtDuplicateToken(token, access, &raw const attributes, 0, kind, duplicate)
    })
}

/// NtSetInformationThread for advapi32's own use: the thread `thread` names (the current
/// thread's pseudo-handle for itself) given `information` as a HANDLE-sized value of `class`
/// (ThreadImpersonationToken: the token to assign, null to stop impersonating).
pub fn set_own_information_thread(
    thread: u32,
    class: u32,
    information: u32,
) -> Result<(), NtStatus> {
    // SAFETY: the service reads the one word in the local, which lives across the call.
    checked(unsafe { raw::NtSetInformationThread(thread, class, &raw const information, 4) })
}
