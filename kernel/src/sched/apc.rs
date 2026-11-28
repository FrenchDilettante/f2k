//! The APC machinery: asynchronous procedure calls queued on a thread and delivered on it.
//!
//! Each thread owns two queues, kernel-mode and user-mode; the kernel queue is delivered here, the
//! user queue on the thread's way back to user mode, through ntdll's KiUserApcDispatcher (see
//! [`crate::user::apc`]).
//!
//! A special (no normal routine) lands after the queued specials, a normal at the tail: delivery
//! runs specials first, then normals in the order queued, on the owning thread. Every special runs
//! its kernel routine to completion; every normal its kernel routine, then — unless gated — its
//! normal routine at the passive level, one at a time. The builtin consumers: the suspend APC,
//! whose normal routine blocks on the thread's suspend semaphore (that is what suspending a thread
//! is), and the exit APC, whose normal routine runs the thread's own exit (that is what terminating
//! another thread is; see [`Dispatcher::request_termination`]).
//!
//! [`Dispatcher::request_termination`]: super::dispatcher::Dispatcher::request_termination
//!
//! Delivery happens wherever a thread resumes execution or stands at a window: the interrupt exit
//! and the service boundary (both through [`super::dispatcher::deliver_pending`], after the
//! dispatch decision) and both context-switch tails (the wait exit and the preemption resume). A
//! queued APC on a Running thread is consumed at the next window; one on a Waiting thread breaks
//! the wait — the wait replays after delivery; one on a Ready thread waits for dispatch, and the
//! resume tail delivers it the moment the thread runs. A window opens for kernel APCs only at the
//! passive level, as Windows 2000's APC interrupt fires only when the level drops below the APC
//! level: a thread holding a short lock (raised to the APC level), or waiting for one, is neither
//! suspended nor terminated nor handed a routine until it lowers, and the next window after that
//! delivers — a wait it enters at the passive level among them, which delivers before it blocks.
//! A normal kernel APC also waits for the thread's critical regions to end (the outermost's end
//! opens a window), and every kernel APC for a scope attached to another process's address space
//! to end (Windows 2000 queues a thread's own APCs in its saved APC state meanwhile).
//!
//! The routines run outside the dispatcher, as Windows 2000's KiDeliverApc releases the APC queue
//! lock before it calls them: the delivery takes the head of the queue in one borrow of the
//! dispatcher, ends it, and calls; a routine that needs the dispatcher (the suspend APC's waits)
//! takes it itself.
//!
//! The APC records are the dispatcher database's: a thread's builtin suspend APC, a waitable
//! timer's completion APC, and the user-APC records QueueUserAPC takes, one per queuing, given back
//! as they leave their queue (delivered or run down), as Windows 2000 allocates a KAPC from the
//! nonpaged pool and frees it. The queues link them by name.
//!
//! The queues are the dispatcher's: every method runs under the dispatcher lock, like the rest of
//! the scheduler, which covers what Windows 2000's ApcQueueLock does (taken under it there).
//!
//! The submodules: `object` (the KAPC record and its initialisation), `queue` (KeInsertQueueApc's
//! insert and arming, the removal and flush), `deliver` (KiDeliverApc's kernel half), `suspend`
//! (the suspend APC and the suspend count) and `rundown` (the queues' rundown at thread exit).

/// The priority increment a suspend wake grants: none.
pub const SUSPEND_WAKE_INCREMENT: i8 = 0;

/// The documented ceiling of a thread's suspend count.
pub const MAX_SUSPEND_COUNT: u8 = 127;

/// The suspend semaphore's count ceiling. Two, because a forced resume can release the semaphore
/// with nobody parked on it (the thread never delivered its suspend APC), and the residue count
/// plus a later release must both fit.
pub const SUSPEND_SEMAPHORE_LIMIT: i32 = 2;

mod deliver;
mod object;
mod queue;
mod rundown;
mod suspend;

#[cfg(target_arch = "x86")]
pub(crate) use deliver::deliver_pending_apcs;
#[cfg(not(target_arch = "x86"))]
pub use deliver::resume_kernel_apcs;
// Outside the module only host tests call the delivery itself; the path stays for every build.
#[cfg_attr(not(test), allow(unused_imports))]
pub use deliver::{deliver_kernel_apcs, ApcDelivery};
pub use object::{
    nop_kernel_routine,
    Apc,
    ApcArgs,
    ApcId,
    ApcMode,
    ApcQueue,
    KernelRoutine,
    NormalRoutine,
};
pub(crate) use suspend::suspend_apc_normal;

/// The host tests' shared rig: kernel objects live at fixed addresses while linked, so it leaks
/// everything it creates.
#[cfg(test)]
mod rig {
    pub(super) use super::*;
    use crate::sched::event::{Event, EventKind};
    pub(super) use crate::sched::list;
    pub(super) use crate::sched::testkit::Rec;
    pub(super) use crate::sched::thread::{Thread, ThreadId, ThreadState};
    use crate::sched::wait::{ClockStamp, WaitDisposition, WaitMode, WaitReason, WaitableId};

    /// Run `t` as the processor's current thread.
    pub(super) fn run(mut d: crate::sched::testkit::Disp, mut t: Rec<Thread>) {
        d.enter(t.id());
        t.state = ThreadState::Running;
    }

    pub(super) fn stamp(interrupt_time: u64, tick: u64) -> ClockStamp {
        ClockStamp {
            interrupt_time,
            tick,
        }
    }

    /// Block `t` on `object` in a kernel-mode wait, asserting the wait parked it.
    pub(super) fn block_on(
        d: crate::sched::testkit::Disp,
        t: Rec<Thread>,
        object: impl Into<WaitableId>,
        timeout: Option<i64>,
    ) {
        block_on_as(d, t, object, WaitMode::Kernel, false, timeout);
    }

    /// Block `t` on `object` in the given mode and alertability, asserting the wait parked it.
    pub(super) fn block_on_as(
        mut d: crate::sched::testkit::Disp,
        t: Rec<Thread>,
        object: impl Into<WaitableId>,
        mode: WaitMode,
        alertable: bool,
        timeout: Option<i64>,
    ) {
        match d.wait_single(
            t,
            object,
            WaitReason::Executive,
            mode,
            alertable,
            timeout,
            stamp(10_000, 5),
        ) {
            WaitDisposition::Yield => {}
            _ => panic!("expected the wait to park the thread"),
        }
    }

    pub(super) fn event(kind: EventKind, signaled: bool) -> &'static Event {
        let ev = Box::leak(Box::new(Event::new(kind, signaled)));
        ev.init();
        ev
    }

    /// The call log the routines record in: thread-local, as the host model runs every delivery on
    /// the test's own thread, so each test owns its log (a special's context is forced nil, so no
    /// plumbing through the records).
    thread_local! {
        static CALLS: std::cell::RefCell<Vec<&'static str>> =
            const { std::cell::RefCell::new(Vec::new()) };
        static ARGUMENTS: std::cell::RefCell<Vec<usize>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    pub(super) fn record(call: &'static str) {
        CALLS.with(|log| log.borrow_mut().push(call));
    }

    pub(super) fn recorded_calls() -> Vec<&'static str> {
        CALLS.with(|log| log.borrow().clone())
    }

    pub(super) fn recorded_arguments() -> Vec<usize> {
        ARGUMENTS.with(|log| log.borrow().clone())
    }

    /// A recording kernel routine: logs the call and the pending flag's state at call time.
    pub(super) fn recording_kernel(_apc: ApcId, _args: &mut ApcArgs) {
        let dispatcher = crate::sched::testkit::installed();
        let pending = dispatcher
            .thread(dispatcher.current().unwrap())
            .kernel_apc_pending;
        record(if pending {
            "kernel:pending-set"
        } else {
            "kernel:pending-clear"
        });
    }

    /// A recording normal routine: logs the call and the first argument it received.
    pub(super) fn recording_normal(
        _thread: ThreadId,
        _context: usize,
        argument1: usize,
        _argument2: usize,
    ) {
        ARGUMENTS.with(|log| log.borrow_mut().push(argument1));
        record("normal");
    }

    /// A special APC with the recording kernel routine.
    pub(super) fn special(t: Rec<Thread>) -> Rec<Apc> {
        let mut apc = crate::sched::testkit::apc();
        apc.init(t, recording_kernel, None, ApcMode::Kernel, 0);
        apc
    }

    /// A normal kernel APC with both routines recording.
    pub(super) fn normal(t: Rec<Thread>) -> Rec<Apc> {
        let mut apc = crate::sched::testkit::apc();
        apc.init(
            t,
            recording_kernel,
            Some(recording_normal),
            ApcMode::Kernel,
            0,
        );
        apc
    }

    /// The APCs queued on `thread`'s kernel queue, in queue order.
    pub(super) fn queued(thread: Rec<Thread>) -> Vec<ApcId> {
        queued_of(thread, ApcMode::Kernel)
    }

    /// The APCs queued on `thread`'s queue of `mode`, in queue order.
    pub(super) fn queued_of(thread: Rec<Thread>, mode: ApcMode) -> Vec<ApcId> {
        let queue = ApcQueue {
            thread: thread.id(),
            mode,
        };
        list::iter(&*crate::sched::testkit::installed(), queue).collect()
    }

    /// A termination's exit APC as the tests bind it: its normal half records the status it ran
    /// with, standing in for the exit (which never returns on the target).
    pub(super) fn recording_exit(
        _thread: ThreadId,
        status: usize,
        _argument1: usize,
        _argument2: usize,
    ) {
        ARGUMENTS.with(|log| log.borrow_mut().push(status));
        record("exit");
    }
}
