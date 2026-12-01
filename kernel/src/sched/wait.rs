//! The wait discipline: how a thread blocks on a waitable object, and how the object wakes it.
//!
//! A waitable object carries a header (Windows 2000's DISPATCHER_HEADER): its kind, its signal
//! state, and the wait blocks parked on it. An event is the header alone; a thread's record is
//! waitable too (it signals once, at termination); a timer is the third kind, and every thread owns
//! one for its wait timeouts.
//!
//! A thread that cannot be satisfied at once plants a wait block on each object's waiters list,
//! chains its blocks circularly, and enters the Waiting state. Whatever wakes it (a signal, a
//! cancellation, an expiry) goes through one exit, [`Dispatcher::unwait`]: it unwinds the chain,
//! cancels the wait's timer, applies the wake boost and the wait charge, and readies the thread. A
//! waiting thread is readied through the wait exit and nothing else.
//!
//! A timeout is the thread's own timer in the timer table, due at the caller's clock reading plus
//! the interval. The clock's expiry work signals each due timer and satisfies its waiters like any
//! other object's; the timer block carries the timeout status from thread setup, so the timeout
//! needs no wake path of its own.
//!
//! Everything links by index within the dispatcher database: a wait block by its thread and slot,
//! an object by its kind's pool and record ([`WaitableId`]). A header embedded in another structure
//! (a lock's event, a file object's, the disk's completion event, as Windows 2000 embeds a KEVENT)
//! is named by its address, which its embedder pins.
//!
//! Everything here runs under the dispatcher lock, serialized on every processor, so there are no
//! races to arbitrate: which of a wake and an expiry "wins" is decided by which takes the lock
//! first, and the loser finds its lists already unwound.
//!
//! The submodules: `header` (the waitable header and its kinds), `block` (wait blocks and the
//! waiters lists), `single` and `multiple` (the wait entries), `satisfy` (signal tests and the
//! satisfy walk), `unwait` (the wait exit), `timeout` (the wait timer, delays, due times),
//! `blocking` (the running thread's block, switch and kernel-APC replay) and `audit`.

mod audit;
mod block;
mod blocking;
mod header;
mod multiple;
#[cfg(test)]
mod rig;
mod satisfy;
mod single;
mod timeout;
mod unwait;

use core::ptr::NonNull;

pub use block::{BlockId, WaitBlock, Waiters, WaitingList};
pub(crate) use blocking::{replay_interval, replay_timeout};
#[cfg(target_arch = "x86")]
pub use blocking::{wait_current_for, wait_current_with};
pub use header::{Header, WaitKind, Waitable};
pub use multiple::MAXIMUM_WAIT_OBJECTS;
pub use timeout::{due_time, wait_interval, Timer};

use super::thread::{Thread, ThreadId};
use crate::status::NtStatus;

/// The low three bits of a waitable kind: the selector that decides whether a satisfied wait
/// consumes the object's signal. The timer kinds share numbers with the event kinds through it.
pub const WAIT_KIND_MASK: u8 = 0x7;

/// The number of wait blocks a thread owns: the builtin set plus its timer block (the last slot).
pub const WAIT_BLOCKS: usize = 4;

/// The slot of the thread's timer block.
pub const TIMER_BLOCK: usize = WAIT_BLOCKS - 1;

/// The priority increment a timer expiry grants its waiters: none.
pub const TIMER_WAKE_INCREMENT: i8 = 0;

/// A waitable object's name: the dispatcher database's record that holds its header, or the
/// address of a header embedded elsewhere.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitableId {
    /// An event object (the event pool's record).
    Event(u16),
    /// A semaphore object.
    Semaphore(u16),
    /// A mutex object.
    Mutex(u16),
    /// A waitable timer object.
    Timer(u16),
    /// A process object: signaled once its process has ended.
    Process(u16),
    /// A thread object: the thread record's own header.
    Thread(ThreadId),
    /// A thread's wait-timeout timer.
    ThreadTimer(ThreadId),
    /// A thread's builtin suspend semaphore.
    Suspend(ThreadId),
    /// A header embedded in a structure outside the database (a lock's event, a file object's, a
    /// device's), named by its address: its embedder keeps it there, alive, and reaches it through
    /// shared borrows only, while anything waits on it or signals it (see [`Waitable`]).
    Embedded(NonNull<Waitable>),
}

/// Why a thread waits. Diagnostic data the dump paths read; the delay wait carries its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum WaitReason {
    /// A wait on a dispatcher object.
    Executive = 0,
    /// A timed sleep.
    DelayExecution = 4,
    /// A suspend delivered through the wait.
    Suspension = 5,
    /// A wait the program asked for.
    UserRequest = 6,
    /// A wait for a message on an LPC port's queue (NtReplyWaitReceivePort).
    WrLpcReceive = 16,
    /// A wait for the reply to an LPC request (NtRequestWaitReplyPort; requests are the LPC plan's
    /// L4).
    #[allow(dead_code)]
    WrLpcReply = 17,
}

/// The mode of a wait; user-mode APC delivery reads it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum WaitMode {
    /// A wait the kernel entered.
    Kernel = 0,
    /// A wait entered for a program.
    User = 1,
}

/// A reading of the kernel clock, taken by the wait's caller: the interrupt time (100 ns units) for
/// due-time math — the clock the timer table expires against, so every due is on one clock, as
/// on Windows 2000 — and the tick count for the wait-time stamp.
#[derive(Clone, Copy)]
pub struct ClockStamp {
    /// The interrupt time.
    pub interrupt_time: u64,
    /// The tick count.
    pub tick: u64,
}

/// What the wait entry decided.
#[derive(Debug, PartialEq, Eq)]
pub enum WaitDisposition {
    /// The wait completed without blocking, with the status.
    Complete(NtStatus),
    /// The thread is Waiting and the caller must switch away. The completion status lands in the
    /// thread's wait-status field when the wake runs; the thread's resume side reads it.
    Yield,
}

/// The alert test every wait entry runs before it would block (Windows 2000's): an alertable
/// user-mode wait with user APCs queued does not block — it arms their delivery (the service
/// boundary runs them on the way out) and completes with the user-APC status; and any user-mode
/// wait, alertable or not, completes so while a delivery is armed already — a terminated thread's,
/// whose exit APC waits at the head of its user queue for its return to user mode. Not while the
/// thread is attached to another process's address space: its user APCs wait for it to be back on
/// its own.
fn test_alert(thread: &mut Thread, mode: WaitMode, alertable: bool) -> Option<NtStatus> {
    if mode != WaitMode::User || thread.attached() {
        return None;
    }
    if alertable && !thread.user_apcs.is_empty() {
        thread.user_apc_pending = true;
        return Some(crate::status::STATUS_USER_APC);
    }
    if thread.user_apc_pending {
        return Some(crate::status::STATUS_USER_APC);
    }
    None
}
