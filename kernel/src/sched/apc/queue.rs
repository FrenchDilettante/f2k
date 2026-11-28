//! Queueing (KeInsertQueueApc and KeRemoveQueueApc): the insert's position and its arming of the
//! thread — the pending flag, and a wake for a wait the APC may break — and the queue's removal
//! and flush.

use super::super::dispatcher::Dispatcher;
use super::super::list;
use super::super::thread::{ThreadId, ThreadState};
use super::super::wait::WaitMode;
use super::{ApcId, ApcMode, ApcQueue};
use crate::interrupt::irql;
use crate::status::{STATUS_KERNEL_APC, STATUS_USER_APC};

impl Dispatcher {
    /// Queue `apc` on its thread, capturing the system arguments. Refused — with nothing touched —
    /// while the thread's APC queuing is off (it is terminating); the inner insert refuses a
    /// double queue. Returns whether the APC was queued.
    pub fn queue_apc(
        &mut self,
        apc: impl Into<ApcId>,
        argument1: usize,
        argument2: usize,
        increment: i8,
    ) -> bool {
        let apc = apc.into();
        let thread = self.apc(apc).queue().thread;
        if !self.thread(thread).apc_queueable {
            return false;
        }
        let record = self.apc_mut(apc);
        record.system_argument1 = argument1;
        record.system_argument2 = argument2;
        self.insert_apc(apc, increment)
    }

    /// The insert: position the APC in its queue and arm its thread. Position — normals at the
    /// tail, specials after every queued special; arming — the kernel pending flag, plus a wake
    /// for a thread whose wait an APC may break. A thread parked in a wait an APC cannot break (it
    /// is not at the passive level, it runs attached to another process's address space, or a
    /// normal APC is gated out by an in-progress normal or a disabled queue) stays parked: the flag
    /// is armed and the delivery happens at the thread's next resume. Returns whether the APC was
    /// queued (a double insert refuses).
    fn insert_apc(&mut self, apc: ApcId, increment: i8) -> bool {
        let record = self.apc(apc);
        if record.inserted {
            return false;
        }
        let queue = record.queue();
        let special = record.normal_routine.is_none();
        if special {
            // A special lands behind the last queued special: walk while the entries are
            // specials, then insert before the first normal (or at the tail if there is none).
            let mut probe = list::first(self, queue);
            while let Some(other) = probe {
                if self.apc(other).normal_routine.is_some() {
                    break;
                }
                probe = self.apc(other).link.next();
            }
            list::insert_before(self, queue, probe, apc);
        } else {
            list::push_back(self, queue, apc);
        }
        self.apc_mut(apc).inserted = true;

        let thread = self.thread_mut(queue.thread);
        match queue.mode {
            ApcMode::Kernel => {
                thread.kernel_apc_pending = true;
                // A Running thread consumes the flag at its next window (the interrupt exit or the
                // service boundary); a Ready or fresh thread at the resume tail that dispatches it.
                if thread.state == ThreadState::Waiting
                    && thread.wait_irql == irql::PASSIVE
                    && !thread.attached()
                    && (special
                        || (thread.kernel_apc_disable == 0 && !thread.kernel_apc_in_progress))
                {
                    self.unwait(queue.thread, STATUS_KERNEL_APC, increment);
                }
            }
            ApcMode::User => {
                // The user arm: an alertable user-mode wait breaks; nothing else (the delivery is
                // the thread's own, on its way back to user mode: `user::apc`). Not while the
                // thread is attached to another process's address space (see `super::attach`): the
                // APC waits queued until the thread is back on its own.
                if thread.state == ThreadState::Waiting
                    && thread.wait_mode == WaitMode::User
                    && thread.wait_alertable
                    && !thread.attached()
                {
                    thread.user_apc_pending = true;
                    self.unwait(queue.thread, STATUS_USER_APC, increment);
                }
            }
        }
        true
    }

    /// Take an APC out of its queue. Returns whether it was queued. When the removal empties the
    /// queue, the mode's pending flag clears. A user-APC record goes back to the free records: its
    /// queuing is over (the delivery has copied what it runs).
    pub fn remove_apc(&mut self, apc: impl Into<ApcId>) -> bool {
        let apc = apc.into();
        let record = self.apc_mut(apc);
        if !record.inserted {
            return false;
        }
        record.inserted = false;
        let queue = record.queue();
        list::remove(self, queue, apc);
        if list::is_empty(self, queue) {
            let thread = self.thread_mut(queue.thread);
            match queue.mode {
                ApcMode::Kernel => thread.kernel_apc_pending = false,
                ApcMode::User => thread.user_apc_pending = false,
            }
        }
        if let ApcId::User(..) = apc {
            self.free_user_apc(apc);
        }
        true
    }

    /// Empty `thread`'s APC queue of `mode`, marking every entry not inserted; the pending flags
    /// are untouched (an armed flag over an empty queue is a harmless residue — the delivery's loop
    /// test never runs), and the user-APC records go back to the free records (Windows 2000's
    /// rundown routine frees the KAPC). Returns how many were queued. A termination's request and
    /// the exit's own start discard the thread's queues through this.
    pub fn flush_apcs(&mut self, thread: ThreadId, mode: ApcMode) -> usize {
        let queue = ApcQueue { thread, mode };
        let mut flushed = 0;
        while let Some(apc) = list::pop_front(self, queue) {
            self.apc_mut(apc).inserted = false;
            if let ApcId::User(..) = apc {
                self.free_user_apc(apc);
            }
            flushed += 1;
        }
        flushed
    }

    /// The first APC of `thread`'s queue of `mode`, none when it is empty.
    pub fn first_apc(&self, thread: ThreadId, mode: ApcMode) -> Option<ApcId> {
        list::first(self, ApcQueue { thread, mode })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::apc::rig::*;
    use crate::sched::event::EventKind;
    use crate::sched::testkit::{dispatcher, process, thread};

    /// A2: the insertion flag is the lifecycle — a double queue refuses with the queue untouched.
    #[test]
    fn the_insertion_flag_is_the_lifecycle() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let apc = special(t);

        assert!(d.queue_apc(apc, 0, 0, 0));
        assert!(apc.inserted());
        assert!(!d.queue_apc(apc, 0, 0, 0), "a double insert refuses");
        assert_eq!(queued(t).len(), 1);
    }

    /// A3: argument capture happens on the queueable path only — a refused insert must not
    /// overwrite an object a caller may inspect or re-queue later.
    #[test]
    fn arguments_capture_on_the_queueable_path_only() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        let apc = special(t);

        t.apc_queueable = false;
        assert!(!d.queue_apc(apc, 7, 8, 0));
        assert_eq!(apc.system_argument1, 0);
        assert_eq!(apc.system_argument2, 0);
        assert!(!apc.inserted());

        t.apc_queueable = true;
        assert!(d.queue_apc(apc, 7, 8, 0));
        assert_eq!(apc.system_argument1, 7);
        assert_eq!(apc.system_argument2, 8);
    }

    /// A4: a terminated thread's insert is refused by the queueable gate — nothing queues, no flag
    /// arms, the terminated record is untouched.
    #[test]
    fn a_terminated_thread_refuses_inserts() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        let apc = special(t);

        t.state = ThreadState::Terminated;
        t.apc_queueable = false;
        assert!(!d.queue_apc(apc, 0, 0, 0));
        assert!(queued(t).is_empty());
        assert!(!t.kernel_apc_pending);
        assert!(!t.user_apc_pending);
    }

    // --- Group B: queue discipline --------------------------------------------

    /// B1: normals queue at the tail, first in first out.
    #[test]
    fn normals_queue_at_the_tail() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let n1 = normal(t);
        let n2 = normal(t);
        let n3 = normal(t);

        d.queue_apc(n1, 0, 0, 0);
        d.queue_apc(n2, 0, 0, 0);
        d.queue_apc(n3, 0, 0, 0);
        assert_eq!(queued(t), vec![n1.id(), n2.id(), n3.id()]);
    }

    /// B2: a special lands after the queued specials and before the first normal, whatever the
    /// insertion order.
    #[test]
    fn specials_land_before_the_first_normal() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let n1 = normal(t);
        let s1 = special(t);
        let s2 = special(t);
        let n2 = normal(t);

        d.queue_apc(n1, 0, 0, 0);
        d.queue_apc(s1, 0, 0, 0);
        d.queue_apc(s2, 0, 0, 0);
        d.queue_apc(n2, 0, 0, 0);
        assert_eq!(queued(t), vec![s1.id(), s2.id(), n1.id(), n2.id()]);
    }

    /// Well past the 64 records a process once had: hundreds of user APCs queued on one thread
    /// from one process, every queuing taking a record, delivered in the order queued (each
    /// delivery takes the head off the queue and its call frame, as `user::apc`'s does), the
    /// records given back as they leave, so as many again take no new chunk. A run-down queue
    /// gives its records back too.
    #[test]
    fn hundreds_of_user_apcs_deliver_in_the_order_queued() {
        const COUNT: usize = 300;
        let pages = &crate::slots::KERNEL_PAGES;
        let mut d = dispatcher();
        let t = thread(process(8));
        run(d, t);
        let queue_all = |mut d: crate::sched::testkit::Disp| {
            for n in 0..COUNT {
                let apc = d.allocate_user_apc(pages).expect("the host's pages");
                crate::user::apc::init(d.apc_mut(apc), t.id(), 0x0040_1000, n as u32);
                assert!(d.queue_apc(apc, n, !n, 0), "APC {n} queued");
            }
        };
        queue_all(d);
        let chunks = d.db.user_apc_chunks;
        assert!(chunks as usize * crate::sched::database::USER_APCS >= COUNT);
        assert_eq!(queued_of(t, ApcMode::User).len(), COUNT);

        let mut delivered = Vec::new();
        while let Some(apc) = d.first_apc(t.id(), ApcMode::User) {
            delivered.push(crate::user::apc::call_frame(d.apc(apc)));
            assert!(d.remove_apc(apc));
        }
        let expected: Vec<[u32; 4]> = (0..COUNT)
            .map(|n| [0x0040_1000, n as u32, n as u32, !n as u32])
            .collect();
        assert_eq!(delivered, expected, "every one, in the order queued");

        queue_all(d);
        assert_eq!(d.db.user_apc_chunks, chunks, "the records came back");
        d.close_apc_queue(t.id());
        assert!(queued_of(t, ApcMode::User).is_empty());
        let mut free = 0;
        let mut next = d.db.free_user_apcs;
        while let Some(apc) = next {
            free += 1;
            next = d.apc(apc).next_free;
        }
        assert_eq!(
            free,
            chunks as usize * crate::sched::database::USER_APCS,
            "the run-down gave every record back"
        );
    }

    /// B3: a user-mode normal queues at the tail of the user queue, like any normal (only the
    /// exit's second stage, [`Dispatcher::queue_user_exit`], goes to the head).
    #[test]
    fn user_normals_queue_at_the_tail_like_any_normal() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let first = normal(t);
        let mut user = crate::sched::testkit::apc();
        user.init(
            t,
            recording_kernel,
            Some(recording_normal),
            ApcMode::User,
            0,
        );

        d.queue_apc(first, 0, 0, 0);
        d.queue_apc(user, 0, 0, 0);
        assert_eq!(
            queued(t),
            vec![first.id()],
            "the user APC queues on its own list, not the kernel one"
        );
        // The user queue holds its one entry, at the tail.
        assert_eq!(queued_of(t, ApcMode::User), vec![user.id()]);
    }

    /// B4: remove — the flag, the unlink, and the pending side effect only when the queue empties.
    #[test]
    fn remove_clears_the_flag_and_the_emptied_queue_s_pending() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let s1 = special(t);
        let n1 = normal(t);

        d.queue_apc(s1, 0, 0, 0);
        d.queue_apc(n1, 0, 0, 0);
        assert!(t.kernel_apc_pending);

        assert!(d.remove_apc(s1));
        assert!(!s1.inserted());
        assert!(
            t.kernel_apc_pending,
            "one entry remains: the flag stays armed"
        );

        assert!(d.remove_apc(n1));
        assert!(!t.kernel_apc_pending, "the queue emptied: the flag clears");

        assert!(!d.remove_apc(n1), "a second remove refuses");
        assert!(queued(t).is_empty());
    }

    /// B5: flush — the queue is emptied with every entry uninserted and unlinked, and the pending
    /// flag is untouched (the armed flag over the empty queue is a harmless residue).
    #[test]
    fn flush_takes_the_queue_and_leaves_the_flag() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let s1 = special(t);
        let n1 = normal(t);

        d.queue_apc(s1, 0, 0, 0);
        d.queue_apc(n1, 0, 0, 0);

        assert_eq!(d.flush_apcs(t.id(), ApcMode::Kernel), 2);
        assert!(!s1.inserted());
        assert!(!n1.inserted());
        assert!(t.kernel_apcs.is_empty(), "the queue is genuinely empty");
        assert!(
            t.kernel_apc_pending,
            "the flush does not touch the pending flag"
        );
        assert!(!s1.link.is_linked() && !n1.link.is_linked());

        // An empty flush takes nothing.
        assert_eq!(d.flush_apcs(t.id(), ApcMode::Kernel), 0);
    }

    // --- Group C: the pending arms ---------------------------------------------

    /// C1: a kernel APC on a Running thread arms the standing window — the flag sets, nothing
    /// moves.
    #[test]
    fn a_kernel_apc_on_a_running_thread_arms_the_window() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let apc = special(t);

        assert!(d.queue_apc(apc, 0, 0, 0));
        assert!(t.kernel_apc_pending);
        assert_eq!(t.state(), ThreadState::Running);
        assert!(d.next_thread().is_none());
        assert!(queued(t).len() == 1);
    }

    /// C2: a special APC breaks a waiting thread's wait at the passive level — the wake is the
    /// ordinary wait exit with the APC status.
    #[test]
    fn a_special_apc_breaks_a_passive_wait() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, false);
        block_on(d, t, ev, Some(1_000_000));
        let apc = special(t);

        assert!(d.queue_apc(apc, 0, 0, 0));
        assert_eq!(t.state(), ThreadState::Ready, "the wait exit readied it");
        assert_eq!(t.wait_status(), STATUS_KERNEL_APC);
        assert!(
            ev.waitable.waiters().is_empty(),
            "the wake unlinked the block"
        );
        assert!(!t.timer.inserted(), "the wake cancelled the wait's timer");
    }

    /// C3: a normal APC's unwait arm is gated by the disable count and the in-progress flag — the
    /// queueing itself never is.
    #[test]
    fn the_normal_apc_unwait_arm_is_gated() {
        let mut d = dispatcher();
        let p = process(8);
        let ev = event(EventKind::Notification, false);

        let mut t1 = thread(p);
        run(d, t1);
        t1.kernel_apc_disable = 1;
        block_on(d, t1, ev, None);

        let t2 = thread(p);
        run(d, t2);
        block_on(d, t2, ev, None);

        let mut t3 = thread(p);
        run(d, t3);
        t3.kernel_apc_in_progress = true;
        block_on(d, t3, ev, None);

        for (i, parked) in [t1, t2, t3].into_iter().enumerate() {
            let apc = normal(parked);
            assert!(d.queue_apc(apc, 0, 0, 0), "the queueing itself is ungated");
            assert!(parked.kernel_apc_pending);
            if i == 1 {
                assert_eq!(
                    parked.state(),
                    ThreadState::Ready,
                    "the ungated one unwaits"
                );
                assert_eq!(parked.wait_status(), STATUS_KERNEL_APC);
            } else {
                assert_eq!(
                    parked.state(),
                    ThreadState::Waiting,
                    "the gated ones stay parked"
                );
            }
        }
    }

    /// C4: the wait-level gate — a wait entered above the passive level is not APC-breakable.
    #[test]
    fn a_wait_above_the_passive_level_is_not_breakable() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, false);
        block_on(d, t, ev, None);
        // The rig-only raised-level wait.
        t.wait_irql = irql::APC;
        let apc = special(t);

        assert!(d.queue_apc(apc, 0, 0, 0));
        assert!(t.kernel_apc_pending);
        assert_eq!(t.state(), ThreadState::Waiting, "the arm refuses to unwait");
    }

    /// C5: a kernel APC on a Ready thread arms nothing but the flag (a suspended spinner is Ready
    /// when the suspend lands).
    #[test]
    fn a_ready_thread_arms_only_the_flag() {
        let mut d = dispatcher();
        let p = process(8);
        let main = thread(p);
        run(d, main);
        let worker = thread(p);
        // The worker is Ready: queued at its priority, not current.
        d.make_ready(worker);
        let apc = normal(worker);

        assert!(d.queue_apc(apc, 0, 0, 0));
        assert!(worker.kernel_apc_pending);
        assert_eq!(worker.state(), ThreadState::Ready);
        assert_eq!(d.current(), Some(main.id()));
        assert!(d.next_thread().is_none());
    }

    /// C6: the user arm — an alertable user-mode wait breaks with the user-APC status; nothing else
    /// does.
    #[test]
    fn the_user_arm_breaks_only_an_alertable_user_wait() {
        let mut d = dispatcher();
        let p = process(8);
        let ev = event(EventKind::Notification, false);

        let t1 = thread(p);
        run(d, t1);
        block_on_as(d, t1, ev, WaitMode::User, true, None);

        let t2 = thread(p);
        run(d, t2);
        block_on_as(d, t2, ev, WaitMode::User, false, None);

        let t3 = thread(p);
        run(d, t3);
        block_on_as(d, t3, ev, WaitMode::Kernel, true, None);

        let t4 = thread(p);
        run(d, t4);

        for (i, parked) in [t1, t2, t3, t4].into_iter().enumerate() {
            let mut apc = crate::sched::testkit::apc();
            apc.init(
                parked,
                recording_kernel,
                Some(recording_normal),
                ApcMode::User,
                0,
            );
            assert!(d.queue_apc(apc, 0, 0, 0));
            if i == 0 {
                assert_eq!(parked.state(), ThreadState::Ready);
                assert_eq!(parked.wait_status(), STATUS_USER_APC);
                assert!(parked.user_apc_pending);
            } else {
                assert!(
                    parked.state() == ThreadState::Waiting
                        || parked.state() == ThreadState::Running,
                    "no other state changes"
                );
                assert!(!parked.user_apc_pending);
            }
        }
    }
}
