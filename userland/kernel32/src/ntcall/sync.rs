//! Events, mutants, semaphores and timers; waits, delays and APCs.

use super::seam::{
    answered,
    checked,
    created,
    out_pointer,
    pointer,
    written,
    Created,
    NtStatus,
    Source,
};
use crate::edge::Out;
use crate::nt::{self, ObjectAttributes};

/// NtCreateEvent: a notification (manual-reset, type 0) or synchronization (auto-reset, type 1)
/// event, signaled when asked, or the named one the attributes bind.
pub fn create_event(
    access: u32,
    attributes: Option<&ObjectAttributes>,
    event_type: u32,
    signaled: bool,
) -> Result<Created, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes (a live
    // reference, or null for none) and what they name.
    created(|handle| unsafe {
        nt::NtCreateEvent(
            handle,
            access,
            pointer(attributes),
            event_type,
            u32::from(signaled),
        )
    })
}

/// NtOpenEvent: a handle with `access` to the event the attributes name.
pub fn open_event(access: u32, attributes: &ObjectAttributes) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes.
    written(|handle| unsafe { nt::NtOpenEvent(handle, access, attributes) })
}

/// NtSetEvent: the event signaled (its previous state not asked for).
pub fn set_event(event: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over a plain value; no previous state asked (null).
    checked(unsafe { nt::NtSetEvent(event, core::ptr::null_mut()) })
}

/// NtClearEvent: the event reset.
pub fn clear_event(event: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over a plain value.
    checked(unsafe { nt::NtClearEvent(event) })
}

/// NtPulseEvent: the event signaled for the waiters present, then left reset (its previous state
/// not asked for).
pub fn pulse_event(event: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over a plain value; no previous state asked (null).
    checked(unsafe { nt::NtPulseEvent(event, core::ptr::null_mut()) })
}

/// NtCreateMutant: a mutant, owned by the caller when asked, or the named one the attributes bind.
pub fn create_mutant(
    access: u32,
    attributes: Option<&ObjectAttributes>,
    owned: bool,
) -> Result<Created, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes (a live
    // reference, or null for none).
    created(|handle| unsafe {
        nt::NtCreateMutant(handle, access, pointer(attributes), u32::from(owned))
    })
}

/// NtOpenMutant: a handle with `access` to the mutant the attributes name.
pub fn open_mutant(access: u32, attributes: &ObjectAttributes) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes.
    written(|handle| unsafe { nt::NtOpenMutant(handle, access, attributes) })
}

/// NtReleaseMutant: one unit of the caller's ownership given up (the previous count not asked
/// for).
pub fn release_mutant(mutant: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over a plain value; no previous count asked (null).
    checked(unsafe { nt::NtReleaseMutant(mutant, core::ptr::null_mut()) })
}

/// NtCreateSemaphore: a semaphore at the initial count with the maximum, or the named one the
/// attributes bind.
pub fn create_semaphore(
    access: u32,
    attributes: Option<&ObjectAttributes>,
    initial: i32,
    maximum: i32,
) -> Result<Created, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes (a live
    // reference, or null for none).
    created(|handle| unsafe {
        nt::NtCreateSemaphore(handle, access, pointer(attributes), initial, maximum)
    })
}

/// NtOpenSemaphore: a handle with `access` to the semaphore the attributes name.
pub fn open_semaphore(access: u32, attributes: &ObjectAttributes) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes.
    written(|handle| unsafe { nt::NtOpenSemaphore(handle, access, attributes) })
}

/// NtReleaseSemaphore: `count` added to the semaphore, the previous count written where asked.
pub fn release_semaphore(
    semaphore: u32,
    count: i32,
    previous: Option<&mut Out<'_, i32>>,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export; the one place it writes is the previous count's, the caller's place
    // (which the service probes) or null.
    checked(unsafe { nt::NtReleaseSemaphore(semaphore, count, out_pointer(previous)) })
}

/// NtCreateTimer: an unarmed notification (manual-reset, type 0) or synchronization (auto-reset,
/// type 1) timer, or the named one the attributes bind.
pub fn create_timer(
    access: u32,
    attributes: Option<&ObjectAttributes>,
    timer_type: u32,
) -> Result<Created, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes (a live
    // reference, or null for none).
    created(|handle| unsafe { nt::NtCreateTimer(handle, access, pointer(attributes), timer_type) })
}

/// NtOpenTimer: a handle with `access` to the timer the attributes name.
pub fn open_timer(access: u32, attributes: &ObjectAttributes) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes.
    written(|handle| unsafe { nt::NtOpenTimer(handle, access, attributes) })
}

/// NtSetTimer: the timer armed for the due time the source's eight bytes hold (a LARGE_INTEGER:
/// a FILETIME when positive, relative 100 ns units when negative), the period in milliseconds,
/// the routine queued as a user APC to the caller with its argument at each expiry (none for
/// zero), resuming the machine when asked; its success (STATUS_TIMER_RESUME_IGNORED when the
/// resume cannot be had). The previous state is not asked for.
pub fn set_timer(
    timer: u32,
    due: Source,
    routine: usize,
    argument: usize,
    resume: bool,
    period: i32,
) -> Result<NtStatus, NtStatus> {
    // SAFETY: ntdll's export: the service probes and reads the due time (kernel32's own bytes, or
    // its caller's under the export's contract) and writes nothing (no previous state asked); the
    // routine is the caller's, which the kernel queues and kernel32 never calls.
    answered(unsafe {
        nt::NtSetTimer(
            timer,
            due.address as *const i64,
            routine,
            argument,
            u32::from(resume),
            period,
            core::ptr::null_mut(),
        )
    })
}

/// NtCancelTimer: the timer disarmed, its signal state left as it was (and not asked for).
pub fn cancel_timer(timer: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over a plain value; no state asked (null).
    checked(unsafe { nt::NtCancelTimer(timer, core::ptr::null_mut()) })
}

// --- Waits, delays and APCs ----------------------------------------------------------------------

/// NtWaitForSingleObject: a wait on the object, alertably when asked, for the relative or absolute
/// timeout (none: forever); its success (STATUS_WAIT_0, STATUS_ABANDONED_0, STATUS_TIMEOUT,
/// STATUS_USER_APC, STATUS_ALERTED).
pub fn wait_for_single_object(
    object: u32,
    alertable: bool,
    timeout: Option<&i64>,
) -> Result<NtStatus, NtStatus> {
    // SAFETY: ntdll's export: it reads the timeout (a live reference, or null for none).
    answered(unsafe { nt::NtWaitForSingleObject(object, u32::from(alertable), pointer(timeout)) })
}

/// NtWaitForMultipleObjects' wait types: all of the objects, or any.
const WAIT_ALL: u32 = 0;
const WAIT_ANY: u32 = 1;

/// NtWaitForMultipleObjects: a wait on every object of the slice (WaitAll) or on any of them
/// (WaitAny), alertably when asked, for the timeout (none: forever); its success.
pub fn wait_for_multiple_objects(
    objects: &[u32],
    wait_all: bool,
    alertable: bool,
    timeout: Option<&i64>,
) -> Result<NtStatus, NtStatus> {
    let wait_type = if wait_all { WAIT_ALL } else { WAIT_ANY };
    // SAFETY: ntdll's export: it reads the slice's handles (their count passed with them) and the
    // timeout (a live reference, or null for none).
    answered(unsafe {
        nt::NtWaitForMultipleObjects(
            objects.len() as u32,
            objects.as_ptr(),
            wait_type,
            u32::from(alertable),
            pointer(timeout),
        )
    })
}

/// NtSignalAndWaitForSingleObject: one object signaled (an event set, a semaphore released by one,
/// a mutant released) and a wait on another begun, nothing running between; the wait's success.
pub fn signal_and_wait(
    signal: u32,
    object: u32,
    alertable: bool,
    timeout: Option<&i64>,
) -> Result<NtStatus, NtStatus> {
    // SAFETY: ntdll's export: it reads the timeout (a live reference, or null for none).
    answered(unsafe {
        nt::NtSignalAndWaitForSingleObject(signal, object, u32::from(alertable), pointer(timeout))
    })
}

/// NtDelayExecution: the calling thread asleep for the interval (relative when negative),
/// alertably when asked; its success (STATUS_USER_APC when an APC ran, STATUS_ALERTED).
pub fn delay_execution(alertable: bool, interval: &i64) -> Result<NtStatus, NtStatus> {
    // SAFETY: ntdll's export: it reads the interval, a live reference.
    answered(unsafe { nt::NtDelayExecution(u32::from(alertable), interval) })
}

/// NtYieldExecution: the processor handed to any ready thread; its success
/// (STATUS_NO_YIELD_PERFORMED when none was ready).
pub fn yield_execution() -> Result<NtStatus, NtStatus> {
    // SAFETY: ntdll's export, without arguments.
    answered(unsafe { nt::NtYieldExecution() })
}

/// NtQueueApcThread: the routine queued on the thread's user-APC queue with its three arguments
/// (the thread runs it when it next waits alertably).
pub fn queue_apc_thread(
    thread: u32,
    routine: usize,
    arguments: [usize; 3],
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over plain values: the kernel queues the routine for the thread to
    // run; kernel32 neither reads nor calls it.
    checked(unsafe {
        nt::NtQueueApcThread(thread, routine, arguments[0], arguments[1], arguments[2])
    })
}
