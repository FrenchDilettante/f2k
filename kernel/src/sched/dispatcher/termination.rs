//! Thread termination: the running thread's retirement, and another thread's exit APC
//! (PspTerminateThreadByPointer).

use super::{Dispatcher, EXIT_APC_INCREMENT};
use crate::sched::apc::ApcId;
use crate::sched::list;
use crate::sched::process::{ProcessRef, ProcessThreads};
use crate::sched::thread::{ThreadId, ThreadState};

impl Dispatcher {
    /// Terminate the running thread: retire it ([`Dispatcher::retire_current`]), then select the
    /// processor's next thread. Returns the selected thread — the caller's context switch enters
    /// it.
    pub fn terminate(&mut self) -> Option<ThreadId> {
        self.retire_current();
        self.select_next()
    }

    /// Retire the running thread, the first half of its termination: signal its object, satisfy
    /// the waits parked on it, leave its process's thread list, mark it Terminated and return the
    /// kernel-stack loan. It keeps the current slot until the caller selects the next thread
    /// ([`Dispatcher::select_next`]), so whatever signals in between (its process's object, for a
    /// last thread) wakes waiters that same selection weighs.
    pub fn retire_current(&mut self) {
        let thread = self.current().expect("terminate without a running thread");
        self.retire(thread);
    }

    /// Terminate `thread`, not the running one (Windows 2000's PspTerminateThreadByPointer): it
    /// runs its own exit, at its next normal kernel APC window. Its queued APCs are discarded (a
    /// suspend's included), its exit APC queued (no-op kernel half, `exit` the normal half,
    /// `status` the context, breaking a breakable wait with the exit increment), and from then on
    /// it takes no APC; then it is force-resumed. A thread in a critical region runs on to the
    /// region's end; one at the APC level (a short lock's holder or waiter) until it lowers; one
    /// that never ran delivers it at startup, before its first user instruction. GetExitCodeThread
    /// reports STILL_ACTIVE until the thread's own exit records the status. False, with nothing
    /// changed, for a thread already terminating (exit APC queued, or its own exit running).
    ///
    /// # Panics
    ///
    /// `thread` is the running thread (it ends through its own exit), or the idle thread.
    pub fn request_termination(
        &mut self,
        thread: impl Into<ThreadId>,
        exit: crate::sched::apc::NormalRoutine,
        status: u32,
    ) -> bool {
        let thread = thread.into();
        assert!(
            Some(thread) != self.current(),
            "the running thread terminates through its own exit"
        );
        assert!(
            Some(thread) != self.idle_thread(),
            "the idle thread never exits"
        );
        let record = self.thread_mut(thread);
        if record.terminate_pending {
            return false;
        }
        record.terminate_pending = true;
        self.discard_apcs(thread);
        self.apc_mut(ApcId::Exit(thread)).init(
            thread,
            crate::sched::apc::nop_kernel_routine,
            Some(exit),
            crate::sched::apc::ApcMode::Kernel,
            status as usize,
        );
        let queued = self.queue_apc(ApcId::Exit(thread), 0, 0, EXIT_APC_INCREMENT);
        debug_assert!(queued, "a thread not terminating takes its exit APC");
        let record = self.thread_mut(thread);
        record.apc_queueable = false;
        // KeForceResumeThread: a suspended thread's counts go and its semaphore is released.
        if record.suspend_count != 0 || record.freeze_count != 0 {
            self.force_resume_thread(thread);
        }
        true
    }

    /// The scheduling teardown every termination ends with: the thread object signals once,
    /// forever, and its waiters wake through the satisfy walk with no priority boost (the exit
    /// path grants none); then the thread leaves its process's list and is Terminated.
    fn retire(&mut self, thread: ThreadId) {
        // The mutexes it holds are abandoned first: their waiters take them before the thread's
        // own waiters wake.
        self.abandon_mutexes(thread);
        let record = self.thread_mut(thread);
        record.waitable.get_mut().signal_state = 1;
        if record.waitable.has_waiters() {
            self.satisfy_waiters(crate::sched::wait::WaitableId::Thread(thread), 0);
        }
        let process = ProcessRef::of(self.thread(thread).process);
        list::remove(self, ProcessThreads(process), thread);
        self.thread_mut(thread).state = ThreadState::Terminated;
        self.owner_mut(thread).stack_count -= 1;
    }
}

#[cfg(test)]
mod tests {
    use crate::sched::apc::{ApcId, ApcMode};
    use crate::sched::dispatcher::rig::{id_of, install_current, run, standby};
    use crate::sched::dispatcher::Dispatcher;
    use crate::sched::testkit::{dispatcher, process, thread, Rec};
    use crate::sched::thread::{Thread, ThreadId, ThreadState};

    /// Termination: the thread is signaled and Terminated, leaves its process's thread list,
    /// returns its kernel stack loan, and the processor's next thread is selected.
    #[test]
    fn terminate_signals_unlinks_and_selects() {
        let mut d = dispatcher();
        let p = process(8);
        let victim = thread(p);
        let survivor = thread(p);
        assert_eq!(unsafe { (*p).stack_count() }, 2);
        run(d, victim);
        d.make_ready(survivor);

        let selected = d.terminate();
        assert_eq!(selected, id_of(survivor));
        assert!(victim.signaled());
        assert_eq!(victim.state(), ThreadState::Terminated);
        assert_eq!(unsafe { (*p).stack_count() }, 1);
        // The survivor is still in the process's thread list.
        assert!(!unsafe { (*p).threads.is_empty() });
        // A second thread terminating empties it.
        standby(d, survivor);
        install_current(d, id_of(survivor).expect("a thread"));
        assert!(!d.terminate().is_none());
        assert_eq!(unsafe { (*p).stack_count() }, 0);
        assert!(unsafe { (*p).threads.is_empty() });
    }

    /// A termination's exit APC whose normal half does nothing: the host model never runs it (the
    /// exit itself is the target's).
    fn exit_normal(_thread: ThreadId, _status: usize, _argument1: usize, _argument2: usize) {}

    /// Whether `t`'s exit APC is queued, its context the exit status `status`.
    fn exit_queued(d: &Dispatcher, t: Rec<Thread>, status: u32) -> bool {
        let apc = d.apc(ApcId::Exit(t.id()));
        apc.inserted() && apc.normal_context == status as usize && apc.mode == ApcMode::Kernel
    }

    /// Terminating a Ready thread queues its exit APC and nothing else: it stays on its queue (the
    /// resume tail that dispatches it delivers the APC), attached, its status recorded, and takes
    /// no other APC from then on.
    #[test]
    fn a_termination_queues_the_exit_apc_on_a_ready_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let running = thread(p);
        let first = thread(p);
        let second = thread(p);
        run(d, running);
        d.make_ready(first);
        d.make_ready(second);

        assert!(d.request_termination(first, exit_normal, 7));
        assert!(exit_queued(&d, first, 7));
        assert!(first.kernel_apc_pending, "armed for the resume tail");
        assert!(first.termination_pending());
        assert!(!first.apc_queueable);
        assert_eq!(
            first.exit_status(),
            crate::ob::STILL_ACTIVE,
            "recorded by its own exit"
        );
        assert_eq!(first.state(), ThreadState::Ready, "it runs its own exit");
        assert_eq!(d.ready_summary, 1 << 8);
        assert_eq!(unsafe { (*p).stack_count() }, 3, "attached until its exit");
        assert_eq!(
            d.suspend_thread(first),
            Err(crate::status::STATUS_THREAD_IS_TERMINATING)
        );
        // The walk of a process-ending termination passes it.
        assert_eq!(d.first_thread_except(p, Some(running.id())), id_of(second));
        assert_eq!(d.audit(), Ok(()));
    }

    /// The Standby thread keeps the standby slot: the switch enters it, and its resume tail
    /// delivers the exit APC.
    #[test]
    fn a_termination_leaves_the_standby_thread_in_its_slot() {
        let mut d = dispatcher();
        let p = process(8);
        let running = thread(p);
        let next = thread(p);
        run(d, running);
        standby(d, next);

        assert!(d.request_termination(next, exit_normal, 1));
        assert_eq!(d.next_thread(), id_of(next));
        assert_eq!(next.state(), ThreadState::Standby);
        assert!(exit_queued(&d, next, 1));
    }

    /// A thread that never ran keeps its exit APC for its startup's delivery, before its first
    /// user instruction: nothing is unlinked, and the readying schedules it.
    #[test]
    fn a_never_readied_thread_keeps_its_exit_apc_for_its_startup() {
        let mut d = dispatcher();
        let p = process(8);
        let running = thread(p);
        let fresh = thread(p);
        run(d, running);

        assert!(d.request_termination(fresh, exit_normal, 0xC000_004B));
        assert_eq!(fresh.state(), ThreadState::Initialized);
        assert!(exit_queued(&d, fresh, 0xC000_004B));
        d.make_ready(fresh);
        assert!(exit_queued(&d, fresh, 0xC000_004B));
        assert_eq!(unsafe { (*p).stack_count() }, 2);
        assert_eq!(d.audit(), Ok(()));
    }

    /// The running thread exits through its own path, never through another's termination.
    #[test]
    #[should_panic(expected = "the running thread terminates through its own exit")]
    fn a_termination_refuses_the_running_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let running = thread(p);
        run(d, running);
        d.request_termination(running, exit_normal, 0);
    }

    /// A thread is terminated once: a second request — or one for a thread running its own exit —
    /// changes nothing, its first status standing in its exit APC.
    #[test]
    fn a_termination_is_requested_once() {
        let mut d = dispatcher();
        let p = process(8);
        let running = thread(p);
        let other = thread(p);
        let mut exiting = thread(p);
        run(d, running);
        d.make_ready(other);
        assert!(d.request_termination(other, exit_normal, 5));
        assert!(!d.request_termination(other, exit_normal, 6));
        assert!(exit_queued(&d, other, 5), "its first status standing");

        // A thread whose own exit runs is marked terminating by it, its queue closed.
        exiting.terminate_pending = true;
        d.close_apc_queue(exiting.id());
        assert!(!d.request_termination(exiting, exit_normal, 6));
        assert!(!exiting.exit_apc.inserted());
    }
}
