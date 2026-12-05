//! The signal side: whether an object satisfies a wait, the take that consumes its signal
//! (KiWaitSatisfy*), and the walk that wakes its waiters (KiWaitTest).

use super::{BlockId, WaitBlock, WaitKind, WaitableId, Waiters};
use crate::sched::dispatcher::Dispatcher;
use crate::sched::list;
use crate::sched::mutex::MutexId;
use crate::sched::thread::ThreadId;
use crate::status::{NtStatus, STATUS_SUCCESS, STATUS_TIMEOUT};

impl Dispatcher {
    /// Whether `object` would satisfy a wait by `thread` now: signaled — or, for a mutex, owned by
    /// `thread` already (the recursion).
    pub(crate) fn signaled_for(&self, object: WaitableId, thread: ThreadId) -> bool {
        match object {
            WaitableId::Mutex(index) => {
                crate::sched::mutex::available_to(self.mutex(MutexId(index)), thread)
            }
            _ => self.waitable(object).signal_state() > 0,
        }
    }

    /// Satisfy `thread`'s claim on `object`, which is [`Dispatcher::signaled_for`] it: a
    /// synchronization flavor's signal is consumed by the take, a semaphore's claim takes exactly
    /// one count, a mutex's one unit of ownership, everything else's stays. Returns the status bits
    /// the take adds to the wait's completion: the abandonment of a mutex its last owner ended
    /// holding, else none.
    pub(crate) fn consume_signal(&mut self, object: WaitableId, thread: ThreadId) -> NtStatus {
        if let WaitableId::Mutex(index) = object {
            return self.acquire_mutex(MutexId(index), thread);
        }
        let waitable = self.header_mut(object);
        match waitable.kind {
            WaitKind::Semaphore => waitable.signal_state -= 1,
            kind if kind.consumes_signal() => waitable.signal_state = 0,
            _ => {}
        }
        STATUS_SUCCESS
    }

    /// Satisfy as many of `object`'s waits as its signal allows: while it is signaled and waiters
    /// are parked, wake the head waiter with `increment`. An auto-reset flavor's signal serves
    /// exactly one waiter; every other kind's serves all present at once.
    pub fn satisfy_waiters(&mut self, object: WaitableId, increment: i8) {
        let waiters = Waiters(object);
        let mut entry = list::first(self, waiters);
        while self.header(object).signal_state > 0 {
            let Some(block) = entry else {
                break;
            };
            let WaitBlock {
                thread,
                key,
                wait_all,
                ..
            } = *self.block(block);

            let status = if wait_all {
                // A wait-all claim needs every object of its chain signaled; otherwise it stays
                // parked and the walk moves on.
                if !self.chain_all_signaled(block) {
                    entry = self.block(block).link.next();
                    continue;
                }
                self.satisfy_chain(block)
            } else {
                self.consume_signal(object, thread)
            };
            let record = self.thread_mut(thread);
            record.wait_status = NtStatus(record.wait_status.0 | status.0);

            self.unwait(thread, key, increment);
            // The wake unlinked the head block: continue from the new head.
            entry = list::first(self, waiters);
        }
    }

    /// Whether every object of a wait-all chain is signaled. The head block's object is the one
    /// under test; the rest are checked here, skipping the timer block — its key, the timeout
    /// status, is the chain's not-an-object marker.
    fn chain_all_signaled(&self, block: BlockId) -> bool {
        let mut probe = self.block(block).next_block;
        while probe != block {
            let WaitBlock {
                key,
                object,
                thread,
                next_block,
                ..
            } = *self.block(probe);
            if key != STATUS_TIMEOUT && !self.signaled_for(object, thread) {
                return false;
            }
            probe = next_block;
        }
        true
    }

    /// Consume the signal of every non-timer object of a wait-all chain, head included. Returns the
    /// status bits the takes add (an abandoned mutex's); the completing object's key enters the
    /// wait status through `unwait` below, as on Windows 2000 the completing object's wait block
    /// contributes its key.
    fn satisfy_chain(&mut self, block: BlockId) -> NtStatus {
        let mut status = STATUS_SUCCESS;
        let mut probe = block;
        loop {
            let WaitBlock {
                key,
                object,
                thread,
                next_block,
                ..
            } = *self.block(probe);
            if key != STATUS_TIMEOUT {
                status = NtStatus(status.0 | self.consume_signal(object, thread).0);
            }
            probe = next_block;
            if probe == block {
                break;
            }
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::event::{EventKind, EVENT_WAKE_INCREMENT};
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;
    use crate::sched::wait::rig::*;

    /// A notification event wakes every waiter present at set time, in wait order, and keeps its
    /// signal.
    #[test]
    fn a_notification_event_wakes_every_waiter_in_order() {
        let mut d = dispatcher();
        let p = process(8);
        let t1 = thread(p);
        let t2 = thread(p);
        let t3 = thread(p);
        let ev = event(EventKind::Notification, false);

        block_on(d, t1, ev, None);
        block_on(d, t2, ev, None);
        block_on(d, t3, ev, None);

        assert_eq!(d.set_event(ev.id(), EVENT_WAKE_INCREMENT), 0);
        assert_eq!(
            ev.signal_state(),
            1,
            "a notification signal outlives the wake"
        );
        assert!(waiters(ev).is_empty());
        for t in [&t1, &t2, &t3] {
            assert_eq!(t.state(), ThreadState::Ready);
            assert_eq!(t.wait_status(), STATUS_SUCCESS);
        }
        // Wake order preserved into the ready queue.
        assert_eq!(d.find_ready(0), some_id(t1));
        assert_eq!(d.find_ready(0), some_id(t2));
        assert_eq!(d.find_ready(0), some_id(t3));
        assert_eq!(d.audit_waits(), Ok(()));
    }

    /// A synchronization event's signal serves exactly one waiter — the head, the oldest — and the
    /// event is clear again after each set.
    #[test]
    fn a_synchronization_event_wakes_exactly_the_head_waiter() {
        let mut d = dispatcher();
        let p = process(8);
        let t1 = thread(p);
        let t2 = thread(p);
        let t3 = thread(p);
        let ev = event(EventKind::Synchronization, false);

        block_on(d, t1, ev, None);
        block_on(d, t2, ev, None);
        block_on(d, t3, ev, None);

        d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
        assert_eq!(t1.state(), ThreadState::Ready);
        assert_eq!(t2.state(), ThreadState::Waiting);
        assert_eq!(t3.state(), ThreadState::Waiting);
        assert_eq!(ev.signal_state(), 0);
        assert_eq!(waiters(ev), vec![t2.id(), t3.id()]);

        d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
        assert_eq!(t2.state(), ThreadState::Ready);
        d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
        assert_eq!(t3.state(), ThreadState::Ready);
        assert!(waiters(ev).is_empty());

        // With nobody left, the signal parks again.
        d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
        assert_eq!(ev.signal_state(), 1);
    }

    /// The synchronization fast path: with a single waiter the set serves it directly and the
    /// signal state is never written — it stays clear, which a one-waiter walk would have left
    /// anyway.
    #[test]
    fn the_synchronization_fast_path_leaves_the_state_clear() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Synchronization, false);

        block_on(d, t, ev, None);
        assert_eq!(d.set_event(ev.id(), EVENT_WAKE_INCREMENT), 0);
        assert_eq!(
            ev.signal_state(),
            0,
            "the state is never written on the fast path"
        );
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(t.wait_status(), STATUS_SUCCESS);
    }

    /// A wait-all head block takes the notification path instead of the fast one: the state is
    /// written, the satisfy walk runs — and a claim whose chain holds an unsignaled object stays
    /// parked under the written signal.
    #[test]
    fn a_wait_all_head_takes_the_notification_path() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let a = event(EventKind::Synchronization, false);
        let b = event(EventKind::Notification, false);

        // A hand-wired wait-all claim: block on A, then grow the chain to a second object block on
        // B (the multiple-object wait that would construct this is not built; the branch it drives
        // is).
        block_on(d, t, a, None);
        let head = t.wait_block_head.expect("parked");
        let second = BlockId::builtin(t.id(), 1);
        d.block_mut(head).wait_all = true;
        let block = d.block_mut(second);
        block.object = b.waitable.id();
        block.key = STATUS_SUCCESS;
        block.wait_all = false;
        block.next_block = head;
        d.block_mut(head).next_block = second;
        list::push_back(&mut *d, Waiters(b.waitable.id()), second);
        assert_eq!(d.audit_waits(), Ok(()));

        d.set_event(a.id(), EVENT_WAKE_INCREMENT);
        assert_eq!(
            a.signal_state(),
            1,
            "the notification path writes the signal"
        );
        assert_eq!(
            t.state(),
            ThreadState::Waiting,
            "the unsignaled B parks the claim"
        );
        assert_eq!(waiters(a), vec![t.id()]);
        assert_eq!(b.signal_state(), 0);
    }
}
