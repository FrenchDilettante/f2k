//! Threads: their information, their context, their suspension and their end.

use core::mem::size_of;

use rtl::pod::Pod;

use super::seam::{checked, pointer, written, Destination, NtStatus, Source};
use crate::nt::{self, ClientId, ObjectAttributes};
use crate::thread::{InitialTeb, CONTEXT_WORDS};

/// THREAD_BASIC_INFORMATION (28 bytes): a thread's exit status (STILL_ACTIVE while it runs), its
/// TEB's address, its process's id and its own, its affinity, its priority and its base priority.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThreadBasicInformation {
    pub exit_status: u32,
    pub teb: u32,
    pub process_id: u32,
    pub thread_id: u32,
    pub affinity_mask: u32,
    pub priority: i32,
    pub base_priority: i32,
}

const _: () = assert!(size_of::<ThreadBasicInformation>() == 28);

// SAFETY: integers, without padding.
unsafe impl Pod for ThreadBasicInformation {}

/// NtQueryInformationThread: the class's value, a `T` of the class's size.
pub fn query_thread<T: Pod>(thread: u32, class: u32) -> Result<T, NtStatus> {
    let mut value = T::zeroed();
    let out = value.as_bytes_mut();
    // SAFETY: ntdll's export: it writes no more than the value's own bytes (their length passed
    // with them), and any bytes make a `T`; no return length asked (null).
    checked(unsafe {
        nt::NtQueryInformationThread(
            thread,
            class,
            out.as_mut_ptr(),
            out.len() as u32,
            core::ptr::null_mut(),
        )
    })?;
    Ok(value)
}

/// NtSetInformationThread: the class's value set from `value`, a `T` of the class's size.
pub fn set_thread<T: Pod>(thread: u32, class: u32, value: &T) -> Result<(), NtStatus> {
    let bytes = value.as_bytes();
    // SAFETY: ntdll's export: it reads the value's own bytes, their length passed with them.
    checked(unsafe {
        nt::NtSetInformationThread(thread, class, bytes.as_ptr(), bytes.len() as u32)
    })
}

/// ThreadBasicInformation, NtQueryInformationThread's class 0.
const THREAD_BASIC_INFORMATION: u32 = 0;

/// A thread's basic information (NtQueryInformationThread, ThreadBasicInformation).
pub fn thread_basic_information(thread: u32) -> Result<ThreadBasicInformation, NtStatus> {
    query_thread(thread, THREAD_BASIC_INFORMATION)
}

/// NtSuspendThread: the thread's suspend count raised; the count it had.
pub fn suspend_thread(thread: u32) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export: it writes the local count.
    written(|previous| unsafe { nt::NtSuspendThread(thread, previous) })
}

/// NtGetContextThread: the register sets the CONTEXT's flags name, read from the thread into it.
pub fn get_context_thread(thread: u32, context: Destination) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export: the service reads the CONTEXT's flags and writes it back (kernel32's
    // own bytes, or its caller's under the export's contract), probing it itself.
    checked(unsafe { nt::NtGetContextThread(thread, context.address as *mut u8) })
}

/// NtSetContextThread: the register sets the CONTEXT's flags name, put into the thread.
pub fn set_context_thread(thread: u32, context: Source) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export: the service reads the CONTEXT (kernel32's own bytes, or its caller's
    // under the export's contract), probing it itself.
    checked(unsafe { nt::NtSetContextThread(thread, context.address as *const u8) })
}

/// NtTerminateThread: the thread the handle names ended with the code. A null handle names the
/// calling thread, which does not return unless refused (as its process's last thread).
pub fn terminate_thread(thread: u32, code: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over plain values. A thread ended runs no more of its frames, and
    // nothing in kernel32 borrows from another thread's stack.
    checked(unsafe { nt::NtTerminateThread(thread, code) })
}

/// LdrShutdownThread: the loader's share of the calling thread's end (its DLLs' thread detach, its
/// TLS given back).
pub fn shutdown_thread() {
    // SAFETY: ntdll's export, without arguments: the loader's own state, under its own lock.
    unsafe { nt::LdrShutdownThread() };
}

/// LdrShutdownProcess: the loader's share of the process's end (its DLLs' process detach).
pub fn shutdown_process() {
    // SAFETY: ntdll's export, without arguments: the loader's own state, under its own lock.
    unsafe { nt::LdrShutdownProcess() };
}

/// NtCreateThread: a thread of `process` on the stack the INITIAL_TEB describes, starting in the
/// CONTEXT, suspended when asked; its handle and client id.
pub fn create_thread(
    process: u32,
    access: u32,
    attributes: Option<&ObjectAttributes>,
    context: &[u32; CONTEXT_WORDS],
    stack: &InitialTeb,
    suspended: bool,
) -> Result<(u32, ClientId), NtStatus> {
    let (mut thread, mut client_id) = (0u32, [0usize; 2]);
    // SAFETY: ntdll's export, over the locals and the structures.
    checked(unsafe {
        nt::NtCreateThread(
            &raw mut thread,
            access,
            pointer(attributes),
            process,
            client_id.as_mut_ptr(),
            context.as_ptr(),
            stack,
            u32::from(suspended),
        )
    })?;
    Ok((
        thread,
        ClientId {
            unique_process: client_id[0],
            unique_thread: client_id[1],
        },
    ))
}

/// NtResumeThread: the thread's suspend count lowered; the count it had.
pub fn resume_thread(thread: u32) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export, over the local above.
    written(|previous| unsafe { nt::NtResumeThread(thread, previous) })
}
