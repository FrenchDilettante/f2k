//! The single-object wait (KeWaitForSingleObject's core) and what every wait entry shares: the
//! park into the Waiting state and the no-wait quantum charge.

use super::{
    test_alert,
    BlockId,
    ClockStamp,
    WaitDisposition,
    WaitMode,
    WaitReason,
    WaitableId,
    Waiters,
    WaitingList,
};
use crate::sched::dispatcher::Dispatcher;
use crate::sched::list;
use crate::sched::thread::{ThreadId, ThreadState};
use crate::sched::{REALTIME_BASE, TIME_CRITICAL_CEILING};
use crate::status::{NtStatus, STATUS_SUCCESS, STATUS_TIMEOUT};

impl Dispatcher {
    /// Wait on the single object `object` names, the thread and the object as their holders name
    /// them: [`Dispatcher::wait_for`]. The names convert inside the dispatcher's borrow, so a
    /// conversion reads no record of the dispatcher's (see the test rig's `Rec`).
    #[allow(clippy::too_many_arguments)]
    pub fn wait_single(
        &mut self,
        thread: impl Into<ThreadId>,
        object: impl Into<WaitableId>,
        reason: WaitReason,
        mode: WaitMode,
        alertable: bool,
        timeout: Option<i64>,
        stamp: ClockStamp,
    ) -> WaitDisposition {
        let thread = thread.into();
        let object = object.into();
        self.wait_for(thread, object, reason, mode, alertable, timeout, stamp)
    }

    /// Wait on a single object. Satisfies the wait at once when the object is signaled or the
    /// timeout is zero or already past; otherwise parks the thread: a wait block on the object, the
    /// state Waiting, the waiting list — and the switch away is the caller's business.
    #[allow(clippy::too_many_arguments)]
    pub fn wait_for(
        &mut self,
        thread: ThreadId,
        object: WaitableId,
        reason: WaitReason,
        mode: WaitMode,
        alertable: bool,
        timeout: Option<i64>,
        stamp: ClockStamp,
    ) -> WaitDisposition {
        // A fresh wait starts from a clean completion status: the wake ORs its status into the
        // field.
        self.thread_mut(thread).wait_status = STATUS_SUCCESS;

        // An already-signaled object satisfies the wait outright. The take consumes an auto-reset
        // flavor's signal; the thread never leaves the Running state, and the wait it did not block
        // on still costs its quantum charge.
        if self.signaled_for(object, thread) {
            let status = self.consume_signal(object, thread);
            self.charge_nowait(thread);
            return WaitDisposition::Complete(NtStatus(STATUS_SUCCESS.0 | status.0));
        }

        // Plant the object block. Its fields are per-wait; the chain is closed below, with the
        // timer block when a timeout arms one.
        let block = BlockId::builtin(thread, 0);
        let record = self.thread_mut(thread);
        record.wait_block_head = Some(block);
        let planted = record.block_mut(block.slot);
        planted.object = object;
        planted.key = STATUS_SUCCESS;
        planted.wait_all = false;
        if timeout.is_none() {
            // No timeout: the one-block chain closes on itself.
            planted.next_block = block;
        }

        // An alertable wait with user APCs queued completes at once, for their delivery.
        if let Some(status) = test_alert(record, mode, alertable) {
            return WaitDisposition::Complete(status);
        }

        // A zero timeout never blocks, even for an instant.
        if timeout == Some(0) {
            self.charge_nowait(thread);
            return WaitDisposition::Complete(STATUS_TIMEOUT);
        }

        if let Some(interval) = timeout {
            // The wait chain: object block, timer block, circularly.
            if !self.arm_timeout(thread, block, block, interval, stamp) {
                // Already past: the wait reports a timeout.
                self.charge_nowait(thread);
                return WaitDisposition::Complete(STATUS_TIMEOUT);
            }
        }

        // Join the object's waiters at the tail: waits satisfy first-blocked-first-woken.
        list::push_back(self, Waiters(object), block);
        self.park(thread, reason, mode, alertable, stamp);
        WaitDisposition::Yield
    }

    /// The block path's bookkeeping: the wait's parameters land on the thread and it joins the
    /// waiting list, in the Waiting state. The switch away is the caller's business.
    pub(super) fn park(
        &mut self,
        thread: ThreadId,
        reason: WaitReason,
        mode: WaitMode,
        alertable: bool,
        stamp: ClockStamp,
    ) {
        let record = self.thread_mut(thread);
        record.wait_alertable = alertable;
        record.wait_mode = mode;
        record.wait_reason = reason;
        record.wait_time = stamp.tick;
        record.state = ThreadState::Waiting;
        list::push_back(self, WaitingList, thread);
    }

    /// The no-wait quantum adjustment: the tail of a wait that was satisfied without blocking. A
    /// variable thread below the time-critical base is charged one unit for the wait; at exhaustion
    /// the quantum resets and the priority decays one step, and when the decay left the priority
    /// alone, an equal-priority ready thread takes the standby slot — the round-robin among equals.
    /// Realtime threads and time-critical bases are not adjusted at all.
    pub(super) fn charge_nowait(&mut self, thread: ThreadId) {
        let record = self.thread(thread);
        if record.priority >= REALTIME_BASE || record.base_priority >= TIME_CRITICAL_CEILING {
            return;
        }
        if self.charge_wait(thread) {
            self.standby_from_ready(self.thread(thread).priority);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::event::EventKind;
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::wait::rig::*;

    /// The block path lands the wait's parameters on the thread and takes it out of scheduling:
    /// Waiting, on the waiting list, on no ready list.
    #[test]
    fn the_block_path_lands_the_wait_fields() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Notification, false);

        match d.wait_single(
            t,
            ev,
            WaitReason::UserRequest,
            WaitMode::User,
            true,
            None,
            stamp(1_000_000, 77),
        ) {
            WaitDisposition::Yield => {}
            _ => panic!("expected the wait to park the thread"),
        }

        assert_eq!(t.state(), ThreadState::Waiting);
        assert_eq!(t.wait_reason(), WaitReason::UserRequest);
        assert_eq!(t.wait_mode(), WaitMode::User);
        assert!(t.wait_alertable());
        assert_eq!(t.wait_time(), 77);
        assert_eq!(t.wait_status(), STATUS_SUCCESS);
        assert_eq!(t.wait_link.list(), Some(WaitingList), "on the waiting list");
        assert!(!t.ready_link.is_linked(), "on no ready list");
        assert_eq!(d.audit_waits(), Ok(()));
    }

    /// An already-signaled notification event satisfies the wait outright: the signal survives the
    /// take, the thread never leaves Running, and the quantum is still charged.
    #[test]
    fn a_signaled_notification_event_satisfies_without_side_effects() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, true);

        assert_eq!(
            d.wait_single(
                t,
                ev,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                None,
                stamp(0, 0)
            ),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(
            ev.signal_state(),
            1,
            "the notification signal survives the take"
        );
        assert!(waiters(ev).is_empty());
        assert_eq!(t.state(), ThreadState::Running);
        assert_eq!(
            t.quantum(),
            5,
            "the wait it did not block on still costs its charge"
        );
        assert_eq!(d.audit_waits(), Ok(()));
    }

    /// An already-signaled synchronization event satisfies the wait and consumes the signal: one
    /// signal serves exactly one waiter, even when the waiter arrives after the signal.
    #[test]
    fn a_signaled_synchronization_event_resets_on_the_take() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Synchronization, true);

        assert_eq!(
            d.wait_single(
                t,
                ev,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                None,
                stamp(0, 0)
            ),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(ev.signal_state(), 0, "the take consumes the parked signal");

        // The next wait on the cleared event cannot be satisfied.
        assert_eq!(
            d.wait_single(
                t,
                ev,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                Some(0),
                stamp(0, 0)
            ),
            complete(STATUS_TIMEOUT)
        );
    }

    /// The satisfaction dispatch keys on the signal state alone: every waitable kind decides by it
    /// (no owner-based branch exists for any kind). The thread object is no exception.
    #[test]
    fn the_satisfaction_dispatch_keys_on_the_signal_state() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let other = thread(p);

        block_on(d, t, other, None);
        assert_eq!(t.state(), ThreadState::Waiting);

        other.waitable.set_signal_state(1);
        d.satisfy_waiters(other.waitable.id(), 0);
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(t.wait_status(), STATUS_SUCCESS);
        assert_eq!(d.audit_waits(), Ok(()));
    }

    /// A zero timeout never blocks, even for an instant: no wait block is linked, the thread stays
    /// Running, and the quantum charge still runs.
    #[test]
    fn a_zero_timeout_never_blocks() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, false);

        assert_eq!(
            d.wait_single(
                t,
                ev,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                Some(0),
                stamp(0, 0)
            ),
            complete(STATUS_TIMEOUT)
        );
        assert!(waiters(ev).is_empty());
        assert_eq!(t.state(), ThreadState::Running);
        assert_eq!(t.quantum(), 5);
    }

    /// At the wait entry, "the object is signaled now" dominates "the deadline passed now": a
    /// satisfied wait reports success even with a zero timeout, which is simply dropped.
    #[test]
    fn a_signaled_object_beats_a_due_deadline() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, true);

        assert_eq!(
            d.wait_single(
                t,
                ev,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                Some(0),
                stamp(0, 0)
            ),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(ev.signal_state(), 1);
    }

    /// A due time already past is the timeout decision's verdict, not the wait's arithmetic: the
    /// wait hands the due time over, trusts the false, and reports a timeout without parking. A
    /// negative interval is an absolute due time — an absolute already past is the shape that
    /// reaches it.
    #[test]
    fn a_due_time_already_past_times_out_at_once() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, false);

        assert_eq!(
            d.wait_single(
                t,
                ev,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                Some(-5),
                stamp(10_000, 0)
            ),
            complete(STATUS_TIMEOUT)
        );
        assert!(waiters(ev).is_empty());
        assert_eq!(t.state(), ThreadState::Running);
        assert!(!t.timer.inserted());
        assert_eq!(
            t.timer.waitable.signal_state(),
            0,
            "the failed insert leaves the timer unsignaled"
        );
        assert_eq!(t.quantum(), 5);
    }

    /// The no-wait quantum adjustment: the charge, the decay (floored only below the base), the
    /// realtime exemption, and the round-robin tail — installed only when the decay left the
    /// priority alone and the standby slot is empty.
    #[test]
    fn the_nowait_charge_exhausts_decays_and_round_robins() {
        let mut d = dispatcher();
        let p = process(8);

        // Exhaustion: the quantum resets and the priority decays one step — 11 - 1 = 10, above the
        // base, so no floor.
        let mut t = thread(p);
        run(d, t);
        t.priority = 11;
        t.set_quantum(1);
        let signaled = event(EventKind::Notification, true);
        assert_eq!(
            d.wait_single(
                t,
                signaled,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                None,
                stamp(0, 0)
            ),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(t.quantum(), 6);
        assert_eq!(t.priority(), 10);
        assert_eq!(t.priority_decrement(), 0);
        assert!(
            d.next_thread().is_none(),
            "a decay that moved the priority installs nobody"
        );

        // A positive quantum survives the charge with no decay.
        let mut t2 = thread(p);
        run(d, t2);
        t2.priority = 11;
        t2.set_quantum(2);
        assert_eq!(
            d.wait_single(
                t2,
                signaled,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                None,
                stamp(0, 0)
            ),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(t2.quantum(), 1);
        assert_eq!(t2.priority(), 11);

        // A realtime thread is never adjusted at all.
        let mut t3 = thread(p);
        run(d, t3);
        t3.priority = 24;
        t3.set_quantum(3);
        assert_eq!(
            d.wait_single(
                t3,
                signaled,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                None,
                stamp(0, 0)
            ),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(t3.quantum(), 3);
        assert_eq!(t3.priority(), 24);

        // The tail: exhaustion at the base leaves the priority alone, and an equal-priority ready
        // thread takes the standby slot — round-robin among equals.
        let mut d2 = dispatcher();
        let mut t4 = thread(p);
        run(d2, t4);
        t4.set_quantum(1);
        let other = thread(p);
        d2.make_ready(other);
        assert_eq!(
            d2.wait_single(
                t4,
                signaled,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                None,
                stamp(0, 0)
            ),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(t4.priority(), 8, "8 - 1 floors back at the base: unchanged");
        assert_eq!(d2.next_thread(), some_id(other));
        assert_eq!(other.state(), ThreadState::Standby);
        assert_eq!(
            t4.state(),
            ThreadState::Running,
            "the running thread keeps the processor until the switch"
        );

        // Exclusivity: a pending standby blocks the install.
        let mut d3 = dispatcher();
        let mut t5 = thread(p);
        run(d3, t5);
        t5.set_quantum(1);
        let mut pending = thread(p);
        pending.priority = 9;
        d3.make_ready(pending);
        assert_eq!(
            d3.next_thread(),
            some_id(pending),
            "the higher arrival took the standby slot"
        );
        assert_eq!(
            d3.wait_single(
                t5,
                signaled,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                None,
                stamp(0, 0)
            ),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(
            d3.next_thread(),
            some_id(pending),
            "the pending standby is left alone"
        );
    }
}
