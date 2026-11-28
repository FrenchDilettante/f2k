//! The APC queues' rundown at thread exit (PspExitThread's), and the exit APC's second stage
//! queued as a user APC (PspExitNormalApc's).

use super::super::dispatcher::Dispatcher;
use super::super::list;
use super::super::thread::ThreadId;
use super::{ApcId, ApcMode, ApcQueue, KernelRoutine, NormalRoutine};

impl Dispatcher {
    /// The exit path's APC steps, as its own exit begins (Windows 2000's PspExitThread disables
    /// the thread's APC queuing and runs its queues down): refuse further queuing on the thread,
    /// and discard what is queued — the user APCs it never turned alertable for (their records
    /// freed), and a kernel APC that had no window before the exit (a suspend, or a
    /// termination's exit APC, which the exit under way supersedes). Nothing delivers on the
    /// thread from here on.
    pub fn close_apc_queue(&mut self, thread: ThreadId) {
        self.thread_mut(thread).apc_queueable = false;
        self.discard_apcs(thread);
    }

    /// The exit APC's second stage queued (Windows 2000's PspExitNormalApc re-queues the exit APC
    /// as a user-mode APC): `thread`'s exit APC, off its kernel queue for its normal half's
    /// delivery, is bound again as a user APC whose kernel routine `exit` runs the thread's exit
    /// (`normal` is the user-mode marker, never reached), `status` its context. It goes to the
    /// head of the user queue, which a termination emptied and which takes nothing more (the
    /// thread's queuing is off), and the thread's user APCs are pending: a user-mode wait it is in,
    /// or enters, completes with STATUS_USER_APC, and its return to user mode delivers the exit
    /// before anything else (see [`crate::user::apc::deliver`]).
    ///
    /// # Panics
    ///
    /// The exit APC is still queued.
    pub fn queue_user_exit(
        &mut self,
        thread: ThreadId,
        exit: KernelRoutine,
        normal: NormalRoutine,
        status: usize,
    ) {
        let apc = ApcId::Exit(thread);
        assert!(!self.apc(apc).inserted, "the exit APC's first stage ran");
        self.apc_mut(apc)
            .init(thread, exit, Some(normal), ApcMode::User, status);
        list::push_front(
            self,
            ApcQueue {
                thread,
                mode: ApcMode::User,
            },
            apc,
        );
        self.apc_mut(apc).inserted = true;
        self.thread_mut(thread).user_apc_pending = true;
    }

    /// Discard `thread`'s queued APCs of both modes and their pending flags.
    pub(in crate::sched) fn discard_apcs(&mut self, thread: ThreadId) {
        self.flush_apcs(thread, ApcMode::Kernel);
        self.flush_apcs(thread, ApcMode::User);
        let record = self.thread_mut(thread);
        record.kernel_apc_pending = false;
        record.user_apc_pending = false;
    }
}

#[cfg(test)]
mod tests {
    use crate::sched::apc::rig::*;
    use crate::sched::apc::{
        deliver_kernel_apcs,
        nop_kernel_routine,
        resume_kernel_apcs,
        ApcDelivery,
    };
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;

    // --- Group G: the terminate side ----------------------------------------------

    /// G1: the exit closes the queue — queuing refuses, and what was queued goes, both modes, with
    /// the pending flags: a kernel APC that had no window before the exit (the exit supersedes
    /// it), and the user APCs the thread never turned alertable for.
    #[test]
    fn the_exit_closes_the_queue() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let kernel = special(t);
        d.queue_apc(kernel, 0, 0, 0);
        let mut user = crate::sched::testkit::apc();
        user.init(
            t,
            nop_kernel_routine,
            Some(recording_normal),
            ApcMode::User,
            0,
        );
        d.queue_apc(user, 0, 0, 0);

        d.close_apc_queue(t.id());
        assert!(!t.apc_queueable);
        assert!(!kernel.inserted() && !user.inserted());
        assert!(t.kernel_apcs.is_empty() && t.user_apcs.is_empty());
        assert!(!t.kernel_apc_pending && !t.user_apc_pending);
        assert!(!d.queue_apc(ApcId::Suspend(t.id()), 0, 0, 0));
        assert!(!t.suspend_apc.inserted());
        assert!(recorded_calls().is_empty(), "nothing delivered");
    }

    /// G2: a suspended thread's exit route — the forced resume wakes the parked delivery so the
    /// thread can run on.
    #[test]
    fn a_suspended_threads_exit_route_force_resumes() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        d.suspend_thread(t).unwrap();
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Parked);

        // The termination's step: the force-resume releases, the wake readies, and the delivery
        // completes — after which the exit closes the queue.
        d.force_resume_thread(t);
        assert_eq!(t.state(), ThreadState::Ready);
        run(d, t);
        resume_kernel_apcs();
        d.close_apc_queue(t.id());
    }

    /// G2b: a suspended thread terminated by another runs its own exit. Parked inside the suspend
    /// APC's normal routine, it is force-resumed, and the exit APC — held off meanwhile by the
    /// normal in progress — delivers once the suspend's routine returns. Suspended but never
    /// dispatched, its queued suspend APC is discarded, and its first delivery runs the exit alone.
    #[test]
    fn a_suspended_thread_terminated_by_another_runs_its_exit() {
        let mut d = dispatcher();
        let p = process(8);
        let suspended = thread(p);
        let killer = thread(p);
        run(d, suspended);
        d.suspend_thread(suspended).unwrap();
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Parked);
        run(d, killer);

        assert!(d.request_termination(suspended, recording_exit, 9));
        assert_eq!(
            suspended.state(),
            ThreadState::Ready,
            "the force-resume woke it"
        );
        assert_eq!(suspended.suspend_count, 0);
        assert!(suspended.suspend_semaphore.waitable.waiters().is_empty());
        assert_eq!(queued(suspended), vec![ApcId::Exit(suspended.id())]);
        assert_eq!(d.select_next(), Some(suspended.id()));
        run(d, suspended);
        resume_kernel_apcs();
        assert_eq!(recorded_calls(), vec!["exit"]);
        assert_eq!(recorded_arguments(), vec![9]);
        assert_eq!(d.audit(), Ok(()));

        // Suspended but never dispatched: the suspend APC is still queued, and the termination
        // discards it before it queues the exit APC.
        let mut d = dispatcher();
        let p = process(8);
        let queued_suspend = thread(p);
        let killer = thread(p);
        run(d, killer);
        d.make_ready(queued_suspend);
        d.suspend_thread(queued_suspend).unwrap();
        assert!(queued_suspend.suspend_apc.inserted());

        assert!(d.request_termination(queued_suspend, recording_exit, 4));
        assert!(!queued_suspend.suspend_apc.inserted());
        assert_eq!(
            queued(queued_suspend),
            vec![ApcId::Exit(queued_suspend.id())]
        );
        assert!(!queued_suspend.apc_queueable);
        assert_eq!(d.select_next(), Some(queued_suspend.id()));
        run(d, queued_suspend);
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert_eq!(recorded_calls(), vec!["exit", "exit"]);
        assert_eq!(recorded_arguments(), vec![9, 4]);
        assert_eq!(d.audit(), Ok(()));
    }

    /// G2d: a thread terminated between its creation and its create's suspend (its process's exit,
    /// run while the creator was switched away mid-create): the suspend is refused and touches
    /// nothing, the readying schedules the thread with its exit APC alone, its first delivery runs
    /// the exit with the termination's status, and the creator's resume finds a count of 0.
    #[test]
    fn a_thread_terminated_before_its_creates_suspend_runs_its_exit() {
        let mut d = dispatcher();
        let p = process(8);
        let fresh = thread(p);
        let creator = thread(p);
        run(d, creator);

        assert!(d.request_termination(fresh, recording_exit, 3));
        assert_eq!(
            d.suspend_thread(fresh),
            Err(crate::status::STATUS_THREAD_IS_TERMINATING)
        );
        assert_eq!(fresh.suspend_count, 0);
        assert!(!fresh.suspend_apc.inserted());
        assert_eq!(queued(fresh), vec![ApcId::Exit(fresh.id())]);

        d.make_ready(fresh);
        assert_eq!(d.resume_thread(fresh), 0, "nothing to resume");
        assert_eq!(fresh.suspend_semaphore.count(), 0, "no count released");
        assert_eq!(d.select_next(), Some(fresh.id()));
        run(d, fresh);
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert_eq!(recorded_calls(), vec!["exit"]);
        assert_eq!(recorded_arguments(), vec![3]);
        assert_eq!(d.audit(), Ok(()));
    }
}
