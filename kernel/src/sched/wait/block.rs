//! Wait blocks (KWAIT_BLOCK) and the lists they link on: an object's waiters, the waiting threads.

use super::{WaitableId, TIMER_BLOCK, WAIT_BLOCKS};
use crate::sched::list::{Link, ListKind};
use crate::sched::thread::ThreadId;
use crate::status::{NtStatus, STATUS_SUCCESS};

/// The waiters of one waitable object: the wait blocks parked on it, oldest first.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Waiters(pub WaitableId);

impl ListKind for Waiters {
    type Entry = BlockId;
}

/// The dispatcher's waiting list: the threads blocked on a wait, for the audit's walk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct WaitingList;

impl ListKind for WaitingList {
    type Entry = ThreadId;
}

/// A wait block's name: its thread and its slot there — a builtin block below [`WAIT_BLOCKS`], a
/// multiple-object wait's block from it on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BlockId {
    pub thread: ThreadId,
    pub slot: u8,
}

impl BlockId {
    /// The thread's builtin block `slot`.
    pub const fn builtin(thread: ThreadId, slot: usize) -> Self {
        BlockId {
            thread,
            slot: slot as u8,
        }
    }

    /// The thread's timer block.
    pub const fn timer(thread: ThreadId) -> Self {
        Self::builtin(thread, TIMER_BLOCK)
    }

    /// The thread's multiple-object wait block for the object at `index`.
    pub const fn multi(thread: ThreadId, index: usize) -> Self {
        BlockId {
            thread,
            slot: (WAIT_BLOCKS + index) as u8,
        }
    }
}

/// One thread's claim on one object: linked on the object's waiters list and chained circularly to
/// the thread's other blocks for the same wait. A thread embeds a fixed set: the first block holds
/// a single-object wait, its timer block joins when the wait carries a timeout, and the timer block
/// alone is a delay.
#[derive(Clone, Copy)]
pub struct WaitBlock {
    /// The waiters-list membership.
    pub(crate) link: Link<Waiters>,
    /// The claiming thread.
    pub(crate) thread: ThreadId,
    /// The claimed object (meaningful while the block is in a wait; the timer block's is
    /// constant).
    pub(crate) object: WaitableId,
    /// The next block of the same wait, circularly.
    pub(crate) next_block: BlockId,
    /// The status this block's satisfaction reports: the object block carries success, the timer
    /// block the timeout.
    pub(crate) key: NtStatus,
    /// Whether the block is a wait-all claim.
    pub(crate) wait_all: bool,
}

impl WaitBlock {
    /// The detached block `id`: its thread's, on no list, chained to itself.
    pub const fn detached(id: BlockId) -> Self {
        WaitBlock {
            link: Link::detached(),
            thread: id.thread,
            object: WaitableId::ThreadTimer(id.thread),
            next_block: id,
            key: STATUS_SUCCESS,
            wait_all: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::event::EventKind;
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::wait::rig::*;
    use crate::sched::wait::WaitKind;
    use crate::status::STATUS_TIMEOUT;

    /// Thread setup wires the wait fields: the thread is a waitable object of its own kind, every
    /// block names its owner, and the timer block's claim is planted once — its object the thread's
    /// own timer, its key the timeout status.
    #[test]
    fn thread_setup_wires_the_wait_fields() {
        let _d = dispatcher();
        let p = process(8);
        let t = thread(p);

        assert_eq!(t.waitable.kind(), WaitKind::Thread);
        assert_eq!(t.waitable.signal_state(), 0);
        assert!(t.waitable.waiters().is_empty());
        assert!(t.wait_blocks.iter().all(|b| b.thread == t.id()));

        let timer_block = &t.wait_blocks[TIMER_BLOCK];
        assert_eq!(timer_block.object, WaitableId::ThreadTimer(t.id()));
        assert_eq!(timer_block.key, STATUS_TIMEOUT);
        assert!(!timer_block.wait_all);

        assert!(!t.timer.inserted());
        assert_eq!(t.timer.due_time(), 0);
        assert!(t.wait_block_head.is_none());
        assert_eq!(t.wait_status(), STATUS_SUCCESS);
    }

    /// The wait chain: without a timeout the object block closes on itself; with one it runs object
    /// block -> timer block -> object block, the timer block parked on the thread's timer.
    #[test]
    fn wait_block_construction() {
        let d = dispatcher();
        let p = process(8);
        let ev = event(EventKind::Notification, false);

        let t1 = thread(p);
        block_on(d, t1, ev, None);
        let head = t1.wait_block_head.expect("parked");
        let block = d.block(head);
        assert_eq!(
            block.next_block, head,
            "the one-block chain closes on itself"
        );
        assert_eq!(block.object, ev.waitable.id());
        assert_eq!(block.key, STATUS_SUCCESS);
        assert!(!block.wait_all);

        let t2 = thread(p);
        block_on(d, t2, ev, Some(1_000_000));
        let head = t2.wait_block_head.expect("parked");
        let timer_block = d.block(head).next_block;
        assert_eq!(timer_block, BlockId::timer(t2.id()));
        assert_eq!(d.block(timer_block).next_block, head);
        assert_eq!(
            d.block(timer_block).link.list(),
            Some(Waiters(WaitableId::ThreadTimer(t2.id())))
        );
        assert!(t2.timer.inserted());
        assert_eq!(t2.timer.due_time(), 10_000 + 1_000_000);
    }

    /// Waiters join the object at the tail: satisfaction order is first-blocked-first-woken.
    #[test]
    fn waiters_join_the_tail() {
        let d = dispatcher();
        let p = process(8);
        let t1 = thread(p);
        let t2 = thread(p);
        let t3 = thread(p);
        let ev = event(EventKind::Notification, false);

        block_on(d, t1, ev, None);
        block_on(d, t2, ev, None);
        block_on(d, t3, ev, None);

        assert_eq!(waiters(ev), vec![t1.id(), t2.id(), t3.id()]);
    }
}
