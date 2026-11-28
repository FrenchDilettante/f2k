//! Exceptions: raised, broken into, unwound.

use rtl::seh::ExceptionRecord;

use super::seam::NtStatus;
use crate::nt;

/// RtlRaiseStatus: the status raised as an exception in the caller (it does not return), as
/// Windows 2000's kernel32 faults where it reads through a missing pointer.
pub fn raise_status(status: NtStatus) -> ! {
    // SAFETY: ntdll's export: it does not return.
    unsafe { nt::RtlRaiseStatus(status) }
}

/// RtlRaiseException: the record raised as an exception in the calling thread (its context
/// captured here); a continued exception returns.
pub fn raise_exception(record: &mut ExceptionRecord) {
    // SAFETY: ntdll's export, over the record (kernel32's own): the dispatch reads it and the
    // handlers it calls may write it.
    unsafe { nt::RtlRaiseException(record) }
}

/// DbgBreakPoint: a breakpoint exception raised inside ntdll; a continued one returns.
pub fn debug_break() {
    // SAFETY: ntdll's export, without arguments.
    unsafe { nt::DbgBreakPoint() }
}

/// RtlUnwind: the calling thread's exception chain unwound to the registration `frame` (each
/// handler above it called to unwind) with the exception's `record`, then a return here.
///
/// # Safety
///
/// `frame` is a registration on the calling thread's chain, and the frames above it are given
/// up: nothing returns to them once their handlers have unwound.
pub unsafe fn unwind(frame: u32, record: &mut ExceptionRecord) {
    // SAFETY: ntdll's export, over the record; the frames the unwind passes are given up (the
    // caller's contract).
    unsafe { nt::RtlUnwind(frame, 0, record, 0) }
}
