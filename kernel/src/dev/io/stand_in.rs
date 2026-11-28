//! What a driver sees of threads and processes: zeroed stand-ins for KTHREADs and EPROCESSes,
//! the client ids, the previous mode, and the system worker a load or an unload stands in for.

use core::sync::atomic::{AtomicU32, Ordering};

use crate::dev::ntddk::*;
use crate::level;
use crate::slots::{entries_per_page, Record, SideTable, KERNEL_PAGES};

/// The thread standing in for Windows 2000's system worker while a load or an unload runs a
/// driver's code: its thread record's index plus one, 0 for none.
static WORKER: AtomicU32 = AtomicU32::new(0);

/// A stand-in's size: an EPROCESS's (0x290), larger than an ETHREAD's (0x240).
const STAND_IN: usize = 0x290;

/// A process's or a thread's stand-in.
#[repr(C, align(16))]
struct StandIn([u8; STAND_IN]);

// SAFETY: writes a whole record.
unsafe impl Record for StandIn {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write_bytes(0, 1) };
    }
}

// The stand-ins: zeroed nonpaged kernel memory (mapped in every address space) a driver may
// read and write, in side tables by thread object index and process index, each made with its
// thread or process and kept for the next at that index, as ETHREADs and EPROCESSes are. The
// System process's is at index 0, the system threads' at the first indices, made at boot.
static THREADS: SideTable<StandIn, { entries_per_page::<StandIn>() }> = SideTable::new();
static PROCESSES: SideTable<StandIn, { entries_per_page::<StandIn>() }> = SideTable::new();

/// Make the stand-in of the thread at object `index`, before the thread runs: false when no
/// page is left for it.
pub fn make_thread_stand_in(index: u16) -> bool {
    THREADS.ensure(index.into(), &KERNEL_PAGES).is_ok()
}

/// Make the stand-in of the process at `index`, before the process runs: false when no page
/// is left for it.
pub fn make_process_stand_in(index: u16) -> bool {
    PROCESSES.ensure(index.into(), &KERNEL_PAGES).is_ok()
}

/// The stand-in of the process at `index`, made with the process.
fn process_stand_in(index: u16) -> u32 {
    PROCESSES
        .address(index.into())
        .expect("a process's stand-in made with the process")
        .as_ptr() as u32
}

/// The System process's stand-in: PsInitialSystemProcess. Made at the first call, at boot,
/// with the system threads' (KeGetCurrentThread on one of them).
pub fn system_process() -> u32 {
    let index = crate::ob::SYSTEM_PROCESS_INDEX;
    assert!(make_process_stand_in(index), "a page at boot");
    for thread in 0..crate::sched::database::SYSTEM_THREADS {
        assert!(make_thread_stand_in(thread), "a page at boot");
    }
    process_stand_in(index)
}

/// Whether the running thread stands in for the system worker (a load or an unload).
fn in_worker() -> bool {
    crate::sched::try_current_thread()
        .is_some_and(|thread| WORKER.load(Ordering::Acquire) == u32::from(thread.index()) + 1)
}

/// The running thread's stand-in: KeGetCurrentThread. Before the scheduler runs, the boot's
/// own thread is the idle thread's.
pub fn current_thread() -> u32 {
    let thread = crate::sched::try_current_thread().unwrap_or(crate::sched::database::IDLE_THREAD);
    THREADS
        .address(thread.index().into())
        .expect("a thread's stand-in made with the thread")
        .as_ptr() as u32
}

/// The current process's stand-in: IoGetCurrentProcess. The System process's while the
/// thread stands in for the worker, or runs for no process.
pub fn current_process() -> u32 {
    match crate::pcr::pcr().threads.process() {
        Some(index) if !in_worker() => process_stand_in(index),
        _ => process_stand_in(crate::ob::SYSTEM_PROCESS_INDEX),
    }
}

/// The System process's client id, as the process listing shows it.
const SYSTEM_PROCESS_ID: u32 = 8;

/// The current process's client id: PsGetCurrentProcessId.
pub fn current_process_id() -> u32 {
    match crate::pcr::pcr().threads.process() {
        Some(index) if !in_worker() => crate::process::pool::record(index).id(),
        _ => SYSTEM_PROCESS_ID,
    }
}

/// The running thread's client id: PsGetCurrentThreadId.
pub fn current_thread_id() -> u32 {
    let Some(thread) = crate::sched::try_current_thread() else {
        return 0;
    };
    level::raised::<crate::level::Dispatch, _>(|dispatch| {
        crate::sched::DISPATCHER
            .get(dispatch)
            .thread(thread)
            .thread_id()
    })
}

/// The previous mode: ExGetPreviousMode. The kernel's for the worker and the kernel's own
/// threads; a program's thread came into the kernel from user mode (every request a driver
/// sees comes through a system service).
pub fn previous_mode() -> u8 {
    if in_worker() || current_thread_id() == 0 {
        KERNEL_MODE
    } else {
        USER_MODE
    }
}

/// Run `body` as the system worker (see [`super`]'s notes).
pub(super) fn as_worker<R>(body: impl FnOnce() -> R) -> R {
    let index = crate::sched::current_thread().index();
    let before = WORKER.swap(u32::from(index) + 1, Ordering::AcqRel);
    let result = body();
    WORKER.store(before, Ordering::Release);
    result
}
