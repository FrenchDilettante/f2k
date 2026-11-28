//! The wait exit (KiUnwaitThread): the one way out of the Waiting state, with its wake boost and
//! wait charge, and its interplay with termination's exit APC.

use super::{Waiters, WaitingList};
use crate::sched::dispatcher::Dispatcher;
use crate::sched::list;
use crate::sched::thread::{ThreadId, ThreadState};
use crate::sched::timer::TimerId;
use crate::status::NtStatus;

impl Dispatcher {
    /// The wait exit: complete `thread`'s wait with `status` and a wake boost of `increment`. This
    /// is the single owner of the Waiting state's exit to the ready ladder — every wake site goes
    /// through it, a termination's exit APC included. It unwinds the wait's blocks from their
    /// objects, leaves the waiting list, cancels the wait's timer if it is still live, applies the
    /// boost with the process's foreground boost added (as [`Dispatcher::wake_boost`]; the
    /// thread's no-boost policy gates it here — the boost itself leaves policy to its caller),
    /// charges the wait, and readies the thread.
    pub fn unwait(&mut self, thread: impl Into<ThreadId>, status: NtStatus, increment: i8) {
        let thread = thread.into();
        let record = self.thread_mut(thread);
        assert!(
            record.state == ThreadState::Waiting,
            "the wait exit runs on a waiting thread"
        );
        // The status is OR'd in, not assigned: a wait may carry a status its wake must preserve.
        record.wait_status = NtStatus(record.wait_status.0 | status.0);
        let disable_boost = record.disable_boost;
        // The foreground boost rides on every wake's increment (see `Dispatcher::wake_boost`),
        // read here while the record is in hand.
        let increment = increment + record.process().foreground_boost;

        self.unwind_wait(thread);

        if !disable_boost {
            self.boost(thread, increment);
        }
        self.charge_wait(thread);
        self.make_ready(thread);
    }

    /// The wait's unwind: unlink every block of `thread`'s chain from the object it is parked on,
    /// leave the waiting list, and cancel the wait's timer if it is still live. The wait exit's
    /// first half.
    pub(in crate::sched) fn unwind_wait(&mut self, thread: ThreadId) {
        let record = self.thread(thread);
        debug_assert!(record.state == ThreadState::Waiting);
        let head = record
            .wait_block_head
            .expect("a waiting thread has a wait chain");
        let mut block = head;
        loop {
            let object = self.block(block).object;
            list::remove(self, Waiters(object), block);
            block = self.block(block).next_block;
            if block == head {
                break;
            }
        }
        list::remove(self, WaitingList, thread);
        // The wait is unwound: no chain to walk until the next one, and the ready path may check.
        let record = self.thread_mut(thread);
        record.wait_block_head = None;

        // A wake beats its timeout: cancel the wait's timer if it is still live.
        if record.timer.inserted {
            self.remove_timer(TimerId::Thread(thread));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::event::{EventKind, EVENT_WAKE_INCREMENT};
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::wait::rig::*;
    use crate::sched::wait::TIMER_WAKE_INCREMENT;
    use crate::status::{STATUS_KERNEL_APC, STATUS_SUCCESS, STATUS_TIMEOUT};

    /// The wait exit's discipline: the status lands (OR'd in), the chain unwinds from every object,
    /// the timer cancels, the boost applies with its gate, the wait is charged, and the thread
    /// readies.
    #[test]
    fn the_wait_exit_unwinds_the_wait() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Notification, false);

        block_on(d, t, ev, Some(1_000_000));
        d.unwait(t, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);

        assert_eq!(t.wait_status(), STATUS_SUCCESS);
        assert!(waiters(ev).is_empty());
        assert!(
            t.timer.waitable.waiters().is_empty(),
            "the timer block left the timer's list"
        );
        assert!(!t.timer.inserted(), "the wake cancelled the timer");
        assert!(
            t.wait_block_head.is_none(),
            "the chain is gone until the next wait"
        );
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(t.priority(), 9, "the wake boost: base 8 plus 1");
        assert_eq!(
            t.quantum(),
            5,
            "boosted to a fresh quantum, then charged for the wait"
        );
        assert_eq!(d.audit_waits(), Ok(()));

        // The status is OR'd in, not assigned: a pre-set status survives the wake. The entry always
        // zeroes the field, so only a wake-time pre-set status can observe the distinction here.
        let mut t2 = thread(p);
        block_on(d, t2, ev, None);
        t2.wait_status = NtStatus(0x80);
        d.unwait(t2, STATUS_SUCCESS, 0);
        assert_eq!(t2.wait_status(), NtStatus(0x80));
    }

    /// Thread termination satisfies the thread object's waiters: the object signals once, forever,
    /// before the scheduling teardown, and a woken waiter is what the processor runs next.
    #[test]
    fn termination_satisfies_the_thread_waiters() {
        let mut d = dispatcher();
        let p = process(8);
        let main = thread(p);
        let child = thread(p);
        run(d, child);

        block_on(d, main, child, None);
        let selected = d.terminate();

        assert!(child.signaled(), "the thread object signals at exit");
        assert_eq!(child.state(), ThreadState::Terminated);
        assert_eq!(main.state(), ThreadState::Ready);
        assert_eq!(main.wait_status(), STATUS_SUCCESS);
        assert_eq!(
            selected,
            some_id(main),
            "the woken waiter is the next thread"
        );
        assert_eq!(d.audit_waits(), Ok(()));
    }

    /// A process's last thread ends in two halves around its process's signal: retired (its
    /// object signals) while it still holds the processor, then the process object signals, then
    /// the next thread is selected — and a waiter only the process's signal woke, in another
    /// process, is one that selection weighs: the higher priority wins it over the thread's waiter.
    #[test]
    fn a_process_signal_between_retirement_and_selection_is_weighed() {
        let mut d = dispatcher();
        let ending = process(8);
        let other = process(8);
        let last = thread(ending);
        let thread_waiter = thread(other);
        let mut process_waiter = thread(other);
        process_waiter.priority = 10;
        run(d, last);
        // The process object's stand-in: a notification object, as the process object's is.
        let process_object = event(EventKind::Notification, false);
        block_on(d, thread_waiter, last, None);
        block_on(d, process_waiter, process_object, None);

        d.retire_current();
        assert!(last.signaled());
        assert_eq!(thread_waiter.state(), ThreadState::Ready);
        assert_eq!(
            process_waiter.state(),
            ThreadState::Waiting,
            "the process has not signalled yet"
        );
        assert_eq!(unsafe { (*ending).stack_count() }, 0);

        process_object.waitable.set_signal_state(1);
        d.satisfy_waiters(process_object.waitable.id(), 0);
        assert_eq!(process_waiter.wait_status(), STATUS_SUCCESS);
        assert_eq!(
            d.select_next(),
            some_id(process_waiter),
            "the process's waiter is weighed by the same switch"
        );
        assert_eq!(d.audit_waits(), Ok(()));
    }

    /// A termination's exit APC whose normal half the host model never runs: the exit is the
    /// target's own.
    fn exit_normal(_thread: ThreadId, _status: usize, _argument1: usize, _argument2: usize) {}

    /// Terminating a parked thread breaks its wait for the exit APC, as any normal kernel APC
    /// breaks a wait it may: the block leaves the object, the thread leaves the waiting list, its
    /// timeout leaves the timer table, and it is readied with the exit increment — the object's
    /// later signal finds nobody. The thread is not ended here: it runs its own exit.
    #[test]
    fn a_termination_breaks_a_parked_wait() {
        let mut d = dispatcher();
        let p = process(8);
        let running = thread(p);
        let parked = thread(p);
        let ev = event(EventKind::Synchronization, false);
        run(d, running);
        block_on(d, parked, ev, Some(1_000_000));
        assert!(parked.timer.inserted);

        assert!(d.request_termination(parked, exit_normal, 9));
        assert!(matches!(
            parked.state(),
            ThreadState::Ready | ThreadState::Standby
        ));
        assert_eq!(parked.wait_status(), STATUS_KERNEL_APC);
        assert!(parked.priority() > 8, "the exit increment");
        assert!(parked.wait_block_head.is_none());
        assert!(!parked.timer.inserted, "the timeout left the table");
        assert!(waiters(ev).is_empty());
        assert!(d.waiting.is_empty());
        assert!(parked.exit_apc.inserted());
        assert_eq!(unsafe { (*p).stack_count() }, 2, "attached until its exit");
        assert_eq!(d.audit(), Ok(()));
        assert_eq!(d.audit_timers(), Ok(()));

        // The event's signal has no one left to wake: it stays signaled.
        ev.waitable.set_signal_state(1);
        d.satisfy_waiters(ev.waitable.id(), 0);
        assert_eq!(ev.signal_state(), 1);
    }

    /// Two threads, one parked on the other's thread object, both terminated in either order: the
    /// waiter's wait breaks for its exit APC, so nothing waits on the other any more; then each
    /// runs its own exit as the selection hands it the processor, and both end Terminated with the
    /// wait structures consistent.
    #[test]
    fn threads_waiting_on_each_other_end_in_turn() {
        for waited_on_first in [true, false] {
            let mut d = dispatcher();
            let p = process(8);
            let running = thread(p);
            let waiter = thread(p);
            let target = thread(p);
            run(d, running);
            d.make_ready(target);
            block_on(d, waiter, target, None);

            let order = if waited_on_first {
                [target, waiter]
            } else {
                [waiter, target]
            };
            for t in order {
                assert!(d.request_termination(t, exit_normal, 1));
            }
            assert!(target.waitable.waiters().is_empty());
            assert_eq!(waiter.wait_status(), STATUS_KERNEL_APC);

            // The running thread leaves the processor, then each terminated thread runs its exit
            // — here, its retire — in the order the selection gives.
            let mut next = d.terminate();
            while let Some(selected) = next.filter(|&t| t == target.id() || t == waiter.id()) {
                d.enter(selected);
                d.thread_mut(selected).state = ThreadState::Running;
                next = d.terminate();
            }
            assert_eq!(waiter.state(), ThreadState::Terminated);
            assert_eq!(target.state(), ThreadState::Terminated);
            assert!(!d.has_schedulable());
            assert_eq!(unsafe { (*p).stack_count() }, 0);
            assert_eq!(d.audit(), Ok(()));
        }
    }

    /// A termination requested for a thread inside a critical region waits for the region's end:
    /// the exit APC is a normal kernel APC, which the region holds off, so the thread keeps its
    /// wait — the object's signal still completes it. It takes no APC from then on, and its
    /// queued ones are discarded. Outside a region the request breaks the wait at once.
    #[test]
    fn a_termination_waits_for_a_critical_region() {
        let mut d = dispatcher();
        let p = process(8);
        let running = thread(p);
        let mut inside = thread(p);
        let outside = thread(p);
        let ev = event(EventKind::Synchronization, false);
        let other = event(EventKind::Synchronization, false);
        run(d, running);
        inside.enter_critical_region();
        block_on(d, inside, ev, Some(1_000_000));
        block_on(d, outside, other, None);

        // A suspend queued inside the region is gated: the wait stays parked.
        assert_eq!(d.suspend_thread(inside), Ok(0));
        assert_eq!(inside.state(), ThreadState::Waiting);
        assert!(inside.suspend_apc.inserted());

        assert!(d.request_termination(inside, exit_normal, 3));
        assert!(inside.termination_pending());
        assert_eq!(inside.state(), ThreadState::Waiting, "the wait runs on");
        assert!(!inside.suspend_apc.inserted(), "queued APCs are discarded");
        assert!(inside.exit_apc.inserted(), "the exit waits for the region");
        assert_eq!(
            d.suspend_thread(inside),
            Err(crate::status::STATUS_THREAD_IS_TERMINATING)
        );
        assert!(
            !d.request_termination(inside, exit_normal, 4),
            "requested once"
        );
        assert_eq!(unsafe { (*p).stack_count() }, 3, "still attached");

        // Its wait completes as any other wait does.
        d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
        assert!(matches!(
            inside.state(),
            ThreadState::Ready | ThreadState::Standby
        ));
        assert_eq!(inside.wait_status(), STATUS_SUCCESS);
        // Leaving the region arms the delivery the region held off.
        assert!(inside.leave_critical_region());
        assert!(inside.kernel_apc_pending);

        assert!(d.request_termination(outside, exit_normal, 3));
        assert!(matches!(
            outside.state(),
            ThreadState::Ready | ThreadState::Standby
        ));
        assert_eq!(outside.wait_status(), STATUS_KERNEL_APC);
        assert!(waiters(other).is_empty());
        assert_eq!(unsafe { (*p).stack_count() }, 3);
        assert_eq!(d.audit(), Ok(()));
    }

    /// A wait inside a scope attached to another process's address space is not broken by a kernel
    /// APC, the exit APC included: the thread's own APCs wait for the scope's end, and the detach
    /// arms their delivery again.
    #[test]
    fn an_attached_wait_holds_the_exit_apc_off() {
        let mut d = dispatcher();
        let p = process(8);
        let target = process(8);
        let running = thread(p);
        let attached = thread(p);
        let ev = event(EventKind::Synchronization, false);
        run(d, running);
        // SAFETY: a leaked test record, live for the test.
        assert!(unsafe { d.attach_space(attached.id(), target) }.is_some());
        block_on(d, attached, ev, None);

        assert!(d.request_termination(attached, exit_normal, 1));
        assert_eq!(
            attached.state(),
            ThreadState::Waiting,
            "the scope's wait runs on"
        );
        d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
        assert!(matches!(
            attached.state(),
            ThreadState::Ready | ThreadState::Standby
        ));
        // A delivery the scope gated has cleared the flag meanwhile.
        let mut attached = attached;
        attached.kernel_apc_pending = false;
        d.detach_space(attached.id());
        assert!(attached.kernel_apc_pending, "the detach arms the delivery");
        assert!(attached.exit_apc.inserted());
    }

    /// The wait exit is the only owner of the Waiting state's exit: it lands the thread on the
    /// ready ladder, never directly on the processor.
    #[test]
    fn the_wait_exit_is_the_only_waiting_state_exit() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Notification, false);

        block_on(d, t, ev, None);
        d.unwait(t, STATUS_SUCCESS, 0);
        assert!(
            t.state() == ThreadState::Ready || t.state() == ThreadState::Standby,
            "the ready ladder, never a direct Running install"
        );
    }

    #[test]
    #[should_panic(expected = "the wait exit runs on a waiting thread")]
    fn the_wait_exit_refuses_a_running_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        d.unwait(t, STATUS_SUCCESS, 0);
    }

    #[test]
    #[should_panic(expected = "the wait exit runs on a waiting thread")]
    fn the_wait_exit_refuses_a_ready_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.state = ThreadState::Ready;
        d.unwait(t, STATUS_SUCCESS, 0);
    }

    #[test]
    #[should_panic(expected = "a waiting thread is readied only through the wait exit")]
    fn the_ready_path_refuses_a_waiting_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Notification, false);
        block_on(d, t, ev, None);
        d.make_ready(t);
    }

    /// The wake boost's cap and gate: computed past the cap lands at the top of the variable band,
    /// a realtime thread gets no boost and a full replenish, and a disabled or debt-carrying thread
    /// gets no boost but is still charged.
    #[test]
    fn the_wake_boost_caps_and_gates() {
        let mut d = dispatcher();
        let p15 = process(15);
        let mut capped = thread(p15);
        capped.priority = 15;
        block_on(d, capped, event(EventKind::Notification, false), None);
        d.unwait(capped, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);
        assert_eq!(capped.priority(), 15, "computed 16 lands capped at 15");
        assert_eq!(
            capped.quantum(),
            6,
            "a time-critical base replenishes instead of charging"
        );

        let p = process(8);
        let mut rt = thread(p);
        rt.priority = 16;
        rt.set_quantum(2);
        block_on(d, rt, event(EventKind::Notification, false), None);
        d.unwait(rt, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);
        assert_eq!(rt.priority(), 16, "realtime: no boost");
        assert_eq!(rt.quantum(), 6, "realtime: full replenish");

        let mut gated = thread(p);
        gated.disable_boost = true;
        gated.set_quantum(6);
        block_on(d, gated, event(EventKind::Notification, false), None);
        d.unwait(gated, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);
        assert_eq!(gated.priority(), 8, "the policy gate refuses the boost");
        assert_eq!(gated.quantum(), 5, "the charge is unconditional");

        let mut indebted = thread(p);
        indebted.priority_decrement = 2;
        indebted.set_quantum(6);
        block_on(d, indebted, event(EventKind::Notification, false), None);
        d.unwait(indebted, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);
        assert_eq!(
            indebted.priority(),
            8,
            "outstanding decay debt refuses the boost"
        );
        assert_eq!(
            indebted.priority_decrement(),
            2,
            "the debt survives a charge that does not exhaust"
        );
        assert_eq!(indebted.quantum(), 5);
    }

    /// The foreground boost (KiUnwaitThread's PsPrioritySeparation): a thread of a process in the
    /// foreground ends every wait with its process's boost added to the wake's increment — an
    /// event's 1, a timeout's 0 — and a background process's thread with the increment alone. The
    /// sum is capped below the realtime band and gated as the increment is.
    #[test]
    fn a_foreground_threads_wait_ends_with_the_foreground_boost() {
        let mut d = dispatcher();
        let foreground = process(8);
        unsafe { (*foreground).set_foreground_boost(2) };
        let background = process(8);

        let t = thread(foreground);
        block_on(d, t, event(EventKind::Notification, false), None);
        d.unwait(t, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);
        assert_eq!(
            t.priority(),
            11,
            "base 8, the event's 1, the foreground's 2"
        );

        let timed_out = thread(foreground);
        block_on(d, timed_out, event(EventKind::Notification, false), None);
        d.unwait(timed_out, STATUS_TIMEOUT, TIMER_WAKE_INCREMENT);
        assert_eq!(
            timed_out.priority(),
            10,
            "a timeout's 0, the foreground's 2"
        );

        let b = thread(background);
        block_on(d, b, event(EventKind::Notification, false), None);
        d.unwait(b, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);
        assert_eq!(b.priority(), 9, "the background: the event's 1 alone");

        let high = process(14);
        unsafe { (*high).set_foreground_boost(2) };
        let capped = thread(high);
        block_on(d, capped, event(EventKind::Notification, false), None);
        d.unwait(capped, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);
        assert_eq!(capped.priority(), 15, "computed 17 lands capped at 15");

        let mut gated = thread(foreground);
        gated.disable_boost = true;
        block_on(d, gated, event(EventKind::Notification, false), None);
        d.unwait(gated, STATUS_SUCCESS, EVENT_WAKE_INCREMENT);
        assert_eq!(
            gated.priority(),
            8,
            "the policy gate refuses the foreground boost too"
        );
    }

    /// The boost changes who runs: a foreground waiter woken by an equal-priority setter with no
    /// increment of its own (a timeout's or a release's 0) still preempts it, by the foreground
    /// boost alone; in the background it queues behind the setter.
    #[test]
    fn the_foreground_boost_lets_a_woken_waiter_preempt_its_setter() {
        let mut d = dispatcher();
        let foreground = process(8);
        unsafe { (*foreground).set_foreground_boost(2) };
        let setter = thread(foreground);
        let waiter = thread(foreground);
        run(d, setter);
        let ev = event(EventKind::Synchronization, false);
        block_on(d, waiter, ev, None);
        d.set_event(ev.id(), 0);
        assert_eq!(
            d.next_thread(),
            Some(waiter.id()),
            "the woken waiter preempts"
        );
        assert_eq!(waiter.priority(), 10);

        let mut d = dispatcher();
        let background = process(8);
        let setter = thread(background);
        let waiter = thread(background);
        run(d, setter);
        let ev = event(EventKind::Synchronization, false);
        block_on(d, waiter, ev, None);
        d.set_event(ev.id(), 0);
        assert_eq!(
            d.next_thread(),
            None,
            "an equal-priority wake waits its turn"
        );
        assert_eq!(waiter.state(), ThreadState::Ready);
    }

    /// The GUI wake boost: win32k sets a GUI thread's queue event with 2, not an event's 1, and
    /// a foreground process's thread takes the foreground boost on top: base 8 runs at 12.
    #[test]
    fn a_gui_wake_boosts_by_two_and_the_foreground_on_top() {
        use crate::win32k::queue::GUI_WAKE_INCREMENT;
        let mut d = dispatcher();
        let background = process(8);
        let t = thread(background);
        let ev = event(EventKind::Synchronization, false);
        block_on(d, t, ev, None);
        d.set_event(ev.id(), GUI_WAKE_INCREMENT);
        assert_eq!(t.priority(), 10);

        let foreground = process(8);
        unsafe { (*foreground).set_foreground_boost(2) };
        let f = thread(foreground);
        let ev = event(EventKind::Synchronization, false);
        block_on(d, f, ev, None);
        d.set_event(ev.id(), GUI_WAKE_INCREMENT);
        assert_eq!(f.priority(), 12);
    }
}
