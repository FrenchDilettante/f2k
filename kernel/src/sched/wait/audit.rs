//! The wait structures' audit: the waiting list, every chain, and every parked block agree.

use super::{BlockId, Waiters, WaitingList};
use crate::sched::dispatcher::Dispatcher;
use crate::sched::list;
use crate::sched::thread::ThreadState;

impl Dispatcher {
    /// The wait structures' audit: the waiting list holds only waiting threads, every block of a
    /// waiting thread's chain is linked on exactly the object it names, and every block parked on
    /// such an object belongs to a waiting thread's chain.
    pub fn audit_waits(&self) -> Result<(), &'static str> {
        for thread in list::iter(self, WaitingList) {
            let record = self.thread(thread);
            if record.state != ThreadState::Waiting {
                return Err("a non-waiting thread is on the waiting list");
            }
            let Some(head) = record.wait_block_head else {
                return Err("a waiting thread has no wait chain");
            };
            // The chain: every block linked, and its object's list holding it.
            let mut block = head;
            loop {
                let link = &self.block(block).link;
                if !link.is_linked() {
                    return Err("a waiting thread's block is unlinked");
                }
                let waiters = Waiters(self.block(block).object);
                if link.list() != Some(waiters)
                    || !list::iter(self, waiters).any(|parked| parked == block)
                {
                    return Err("a wait block is not on its object's list");
                }
                // The reverse: every block parked on this object belongs to a waiting thread's
                // chain.
                for other in list::iter(self, waiters) {
                    let owner = self.thread(self.block(other).thread);
                    if owner.state != ThreadState::Waiting
                        || !self.chain_holds(owner.wait_block_head, other)
                    {
                        return Err("a parked block has no waiting owner");
                    }
                }
                block = self.block(block).next_block;
                if block == head {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Whether the chain from `head` (a circular wait-block chain; none between waits) holds
    /// `block`.
    fn chain_holds(&self, head: Option<BlockId>, block: BlockId) -> bool {
        let Some(head) = head else {
            return false;
        };
        let mut probe = head;
        loop {
            if probe == block {
                return true;
            }
            probe = self.block(probe).next_block;
            if probe == head {
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::event::{EventKind, EVENT_WAKE_INCREMENT};
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::wait::rig::*;

    /// The wait-structure audit: consistent across objects and threads mid-flight and after wakes;
    /// a non-waiting thread on the waiting list is an audit failure.
    #[test]
    fn the_wait_audit_tracks_the_structures() {
        let mut d = dispatcher();
        let p = process(8);
        let ev_a = event(EventKind::Notification, false);
        let ev_b = event(EventKind::Synchronization, false);

        let t1 = thread(p);
        let t2 = thread(p);
        let t3 = thread(p);
        block_on(d, t1, ev_a, Some(1_000_000));
        block_on(d, t2, ev_a, None);
        block_on(d, t3, ev_b, None);
        assert_eq!(d.audit_waits(), Ok(()), "mid-flight");

        d.set_event(ev_a.id(), EVENT_WAKE_INCREMENT);
        assert_eq!(d.audit_waits(), Ok(()), "after the wake");

        // The negative: a thread on the waiting list that is not waiting is an audit failure.
        let stray = thread(p);
        list::push_back(&mut *d, WaitingList, stray.id());
        assert!(d.audit_waits().is_err());
    }
}
