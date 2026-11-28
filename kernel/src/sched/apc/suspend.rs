//! The suspend consumer: a thread's builtin suspend APC, whose normal half parks the thread on its
//! suspend semaphore, and the suspend count that arms it (KeSuspendThread, KeResumeThread,
//! KeForceResumeThread).

use super::super::dispatcher::Dispatcher;
use super::super::thread::ThreadId;
#[cfg(not(target_arch = "x86"))]
use super::super::wait::WaitMode;
use super::super::wait::{WaitReason, WaitableId};
use super::{ApcId, MAX_SUSPEND_COUNT, SUSPEND_WAKE_INCREMENT};
#[cfg(not(target_arch = "x86"))]
use crate::level::Dispatch;
use crate::status::{NtStatus, STATUS_SUSPEND_COUNT_EXCEEDED, STATUS_THREAD_IS_TERMINATING};

/// The suspend APC's normal half: block the thread on its own suspend semaphore — kernel mode,
/// nonalertable, no timeout. A resume releases the semaphore and this returns into its delivery's
/// tail; until one does, the thread is suspended.
pub(crate) fn suspend_apc_normal(
    thread: ThreadId,
    _context: usize,
    _argument1: usize,
    _argument2: usize,
) {
    // The real park: the shared blocking entry, whose replay loop re-plants the wait if a kernel
    // APC breaks it.
    #[cfg(target_arch = "x86")]
    super::super::wait::wait_current_for(WaitableId::Suspend(thread), WaitReason::Suspension, None);
    // The host model: park through the wait entry; the delivery observes the Waiting state and its
    // driver continues it after the wake.
    #[cfg(not(target_arch = "x86"))]
    {
        let stamp = super::super::wait::ClockStamp {
            interrupt_time: 0,
            tick: 0,
        };
        let _ = crate::level::raised::<Dispatch, _>(|dispatch| {
            super::super::DISPATCHER.get(dispatch).wait_for(
                thread,
                WaitableId::Suspend(thread),
                WaitReason::Suspension,
                WaitMode::Kernel,
                false,
                None,
                stamp,
            )
        });
    }
}

impl Dispatcher {
    /// Suspend `thread`: bump its suspend count and, at zero, arm its builtin suspend APC — the
    /// APC's delivery is what actually parks the thread. Above zero the count alone rises: one
    /// suspend APC holds any depth. Returns the previous count; refused outright (nothing touched)
    /// at the documented maximum or on a thread whose APC queuing is off (it is terminating).
    pub fn suspend_thread(&mut self, thread: impl Into<ThreadId>) -> Result<u8, NtStatus> {
        let thread = thread.into();
        let record = self.thread_mut(thread);
        let old = record.suspend_count;
        if old == MAX_SUSPEND_COUNT {
            return Err(STATUS_SUSPEND_COUNT_EXCEEDED);
        }
        if !record.apc_queueable {
            return Err(STATUS_THREAD_IS_TERMINATING);
        }
        record.suspend_count += 1;
        if old == 0
            && record.freeze_count == 0
            && !self.queue_apc(ApcId::Suspend(thread), 0, 0, SUSPEND_WAKE_INCREMENT)
        {
            // The suspend APC is still queued from an earlier suspend that a resume undid before
            // the thread ever delivered it: that resume released a count with nobody parked. The
            // queued APC serves this suspend; the count it would find must go, or its wait would
            // be satisfied at once and the thread would run on.
            let semaphore = self.thread_mut(thread).suspend_semaphore.waitable.get_mut();
            if semaphore.signal_state > 0 {
                semaphore.signal_state -= 1;
            }
        }
        Ok(old)
    }

    /// Resume `thread`: at one — and no freeze — release the suspend semaphore, which wakes the
    /// thread the suspend APC parked; above one the count alone drops. A thread nobody suspended
    /// is a no-op. Returns the previous count.
    pub fn resume_thread(&mut self, thread: impl Into<ThreadId>) -> u8 {
        let thread = thread.into();
        let record = self.thread_mut(thread);
        let old = record.suspend_count;
        if old != 0 {
            record.suspend_count -= 1;
            if record.suspend_count == 0 && record.freeze_count == 0 {
                self.release_suspend_semaphore(thread);
            }
        }
        old
    }

    /// Force-resume `thread`: zero both counts and release the semaphore unconditionally — the
    /// exit route for a thread terminated while suspended (it must run its own exit, so whatever
    /// parked it is released). The release may land with nobody parked: the residue count stays for
    /// the next delivery's satisfied wait to consume, bounded by the semaphore's ceiling. Returns
    /// the sum of the two counts.
    pub fn force_resume_thread(&mut self, thread: impl Into<ThreadId>) -> u32 {
        let thread = thread.into();
        let record = self.thread_mut(thread);
        let old = record.suspend_count as u32 + record.freeze_count as u32;
        record.freeze_count = 0;
        record.suspend_count = 0;
        self.release_suspend_semaphore(thread);
        old
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::apc::rig::*;
    use crate::sched::apc::{deliver_kernel_apcs, resume_kernel_apcs, ApcDelivery};
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;
    use crate::sched::wait::WaitMode;

    // --- Group F: the suspend consumer -------------------------------------------

    /// F1: the count table, suspend side — the APC queues once at zero, and above zero only the
    /// count rises. The returns are the previous counts.
    #[test]
    fn suspend_queues_once_and_returns_the_previous_count() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);

        assert_eq!(d.suspend_thread(t), Ok(0));
        assert_eq!(t.suspend_count, 1);
        assert!(t.suspend_apc.inserted());
        assert!(t.kernel_apc_pending, "armed per its state (Running)");

        assert_eq!(d.suspend_thread(t), Ok(1));
        assert_eq!(t.suspend_count, 2);
        assert!(queued(t).len() == 1, "the APC is not re-queued");
    }

    /// F2: the count table, resume side — the release happens at one only; a resume at zero is a
    /// no-op returning zero.
    #[test]
    fn resume_releases_at_one_and_no_ops_at_zero() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        d.suspend_thread(t).unwrap();
        d.suspend_thread(t).unwrap();

        assert_eq!(d.resume_thread(t), 2);
        assert_eq!(t.suspend_count, 1);
        assert_eq!(t.suspend_semaphore.count(), 0, "no release yet");

        assert_eq!(d.resume_thread(t), 1);
        assert_eq!(t.suspend_count, 0);
        assert_eq!(t.suspend_semaphore.count(), 1, "the release happened");

        assert_eq!(d.resume_thread(t), 0);
        assert_eq!(
            t.suspend_semaphore.count(),
            1,
            "the no-op row releases nothing"
        );
    }

    /// F3: the overflow — the count stays at the documented maximum and the caller sees the error.
    #[test]
    fn the_suspend_overflow_is_refused() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        t.suspend_count = MAX_SUSPEND_COUNT;

        assert_eq!(
            d.suspend_thread(t),
            Err(crate::status::STATUS_SUSPEND_COUNT_EXCEEDED)
        );
        assert_eq!(t.suspend_count, MAX_SUSPEND_COUNT);
        assert!(!t.suspend_apc.inserted());
    }

    /// F4: the suspend APC's delivery — the nop kernel half, then the normal half parks the thread
    /// on its own suspend semaphore; the delivery suspends inside the routine with the in-progress
    /// flag set, and the resume's wake completes it.
    #[test]
    fn the_suspend_apc_delivery_parks_and_resumes() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        d.suspend_thread(t).unwrap();

        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Parked);
        assert_eq!(t.state(), ThreadState::Waiting);
        assert_eq!(t.wait_reason, WaitReason::Suspension);
        assert_eq!(t.wait_mode, WaitMode::Kernel);
        assert!(!t.wait_alertable);
        assert!(!t.timer.inserted(), "no timeout");
        assert_eq!(t.suspend_semaphore.count(), 0);
        assert!(!t.suspend_apc.inserted(), "the APC was taken for delivery");
        assert!(
            t.kernel_apc_in_progress,
            "the delivery is suspended mid-routine"
        );

        // The resume: the release wakes the parked thread through the satisfy walk; the dispatcher
        // re-runs it (the host driver of the switch the release would schedule).
        assert_eq!(d.resume_thread(t), 1);
        assert_eq!(t.state(), ThreadState::Ready);
        run(d, t);

        // The parked delivery's continuation: the routine returns, the bracket closes, the queue
        // is empty, and the thread is Running and un-suspended.
        resume_kernel_apcs();
        assert!(!t.kernel_apc_in_progress);
        assert!(t.kernel_apcs.is_empty());
        assert_eq!(
            t.suspend_semaphore.count(),
            0,
            "the satisfied wait consumed it"
        );
    }

    /// F6b: a suspend that finds the APC still queued — an earlier suspend that a resume undid
    /// before the thread delivered it — takes back the count that resume left with nobody parked:
    /// the queued APC then parks the thread, however many such pairs came before.
    #[test]
    fn a_suspend_over_a_still_queued_apc_takes_back_the_residue() {
        let mut d = dispatcher();
        let p = process(8);
        let target = thread(p);
        let caller = thread(p);
        run(d, caller);
        d.make_ready(target);

        for _ in 0..3 {
            assert_eq!(d.suspend_thread(target), Ok(0));
            assert_eq!(d.resume_thread(target), 1);
        }
        assert_eq!(d.suspend_thread(target), Ok(0));
        assert!(target.suspend_apc.inserted());
        assert_eq!(target.suspend_semaphore.count(), 0, "no residue left");

        // The target runs and delivers: it parks, suspended.
        run(d, target);
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Parked);
        assert_eq!(target.state(), ThreadState::Waiting);
    }

    /// F7: force-resume — the exit route's unconditional release, waiter or not; the waiter-less
    /// release leaves the residue count.
    #[test]
    fn force_resume_releases_waiter_or_not() {
        // (a): the parked case — the release wakes exactly like a resume.
        let mut d = dispatcher();
        let p = process(8);
        let parked = thread(p);
        run(d, parked);
        d.suspend_thread(parked).unwrap();
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Parked);

        assert_eq!(d.force_resume_thread(parked), 1);
        assert_eq!(parked.suspend_count, 0);
        assert_eq!(parked.freeze_count, 0);
        assert_eq!(parked.state(), ThreadState::Ready);

        // (b): the undelivered case — the APC is queued but its thread was never dispatched, so
        // the release lands with nobody parked and the residue count stays.
        let mut d = dispatcher();
        let p = process(8);
        let ready = thread(p);
        run(d, ready);
        d.suspend_thread(ready).unwrap();
        assert_eq!(
            ready.state(),
            ThreadState::Running,
            "the C1 arm: no movement"
        );

        assert_eq!(d.force_resume_thread(ready), 1);
        assert_eq!(ready.suspend_count, 0);
        assert_eq!(
            ready.suspend_semaphore.count(),
            1,
            "the waiter-less residue"
        );
        // The queued APC stays: a delivery that finds the count signaled takes it at once.
        assert!(ready.suspend_apc.inserted());
    }

    /// F8: the freeze-count rows — the gates read the constant-zero field; the rows hold at zero
    /// (F1/F2's table) and the gate is live data.
    #[test]
    fn the_freeze_gates_read_the_constant_zero_field() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);

        // The rig-only producer: a frozen thread's suspend raises the count without queueing, and
        // its resume lowers it without releasing.
        t.freeze_count = 1;
        assert_eq!(d.suspend_thread(t), Ok(0));
        assert_eq!(t.suspend_count, 1);
        assert!(
            !t.suspend_apc.inserted(),
            "the freeze gate refused the queue"
        );
        assert_eq!(d.resume_thread(t), 1);
        assert_eq!(t.suspend_count, 0);
        assert_eq!(t.suspend_semaphore.count(), 0, "no release");

        // The forced resume zeroes both.
        t.freeze_count = 1;
        t.suspend_count = 1;
        assert_eq!(d.force_resume_thread(t), 2);
        assert_eq!(t.freeze_count, 0);
        assert_eq!(t.suspend_count, 0);
        assert_eq!(t.suspend_semaphore.count(), 1);

        // The real state: with the field at its actual zero, the count table of F1/F2 holds.
        assert_eq!(d.suspend_thread(t), Ok(0));
        assert!(t.suspend_apc.inserted());
    }

    /// G3: suspend of an exiting or exited thread is refused — the count does not move.
    #[test]
    fn suspend_of_a_terminated_thread_is_refused() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        t.state = ThreadState::Terminated;
        d.close_apc_queue(t.id());

        assert_eq!(
            d.suspend_thread(t),
            Err(crate::status::STATUS_THREAD_IS_TERMINATING)
        );
        assert_eq!(t.suspend_count, 0);
        assert!(!t.suspend_apc.inserted());
    }
}
