//! The multiple-object wait (KeWaitForMultipleObjects): wait-any and wait-all.

use super::{
    test_alert,
    BlockId,
    ClockStamp,
    WaitBlock,
    WaitDisposition,
    WaitMode,
    WaitReason,
    WaitableId,
    Waiters,
};
use crate::sched::dispatcher::Dispatcher;
use crate::sched::list::{self, Link};
use crate::sched::thread::ThreadId;
use crate::status::{NtStatus, STATUS_SUCCESS, STATUS_TIMEOUT};

/// The most objects one wait may name: the documented MAXIMUM_WAIT_OBJECTS.
pub const MAXIMUM_WAIT_OBJECTS: usize = 64;

impl Dispatcher {
    /// Wait on several objects at once, the thread as its holder names it:
    /// [`Dispatcher::wait_for_multiple`].
    #[allow(clippy::too_many_arguments)]
    pub fn wait_multiple(
        &mut self,
        thread: impl Into<ThreadId>,
        objects: &[WaitableId],
        wait_all: bool,
        reason: WaitReason,
        mode: WaitMode,
        alertable: bool,
        timeout: Option<i64>,
        stamp: ClockStamp,
    ) -> WaitDisposition {
        let thread = thread.into();
        self.wait_for_multiple(
            thread, objects, wait_all, reason, mode, alertable, timeout, stamp,
        )
    }

    /// Wait on several objects at once, through the thread's multiple-wait blocks — one per object.
    /// A wait-any is satisfied by the lowest-indexed object signaled for the thread and completes
    /// with that index; a wait-all only once every object is, taking them all at once, and
    /// completes with success. An abandoned mutex's take adds the abandonment to the status.
    /// Otherwise the thread parks with a block on every object (wait-any keys are the indexes,
    /// wait-all keys success), chained circularly with the timer block when a timeout arms one. The
    /// caller validates the count and, for a wait-all, that no object repeats.
    #[allow(clippy::too_many_arguments)]
    pub fn wait_for_multiple(
        &mut self,
        thread: ThreadId,
        objects: &[WaitableId],
        wait_all: bool,
        reason: WaitReason,
        mode: WaitMode,
        alertable: bool,
        timeout: Option<i64>,
        stamp: ClockStamp,
    ) -> WaitDisposition {
        debug_assert!(!objects.is_empty() && objects.len() <= MAXIMUM_WAIT_OBJECTS);
        self.thread_mut(thread).wait_status = STATUS_SUCCESS;
        if wait_all {
            if objects
                .iter()
                .all(|&object| self.signaled_for(object, thread))
            {
                let mut status = STATUS_SUCCESS;
                for &object in objects {
                    status = NtStatus(status.0 | self.consume_signal(object, thread).0);
                }
                self.charge_nowait(thread);
                return WaitDisposition::Complete(status);
            }
        } else if let Some(index) = objects
            .iter()
            .position(|&object| self.signaled_for(object, thread))
        {
            let status = self.consume_signal(objects[index], thread);
            self.charge_nowait(thread);
            return WaitDisposition::Complete(NtStatus(index as u32 | status.0));
        }

        if let Some(status) = test_alert(self.thread_mut(thread), mode, alertable) {
            return WaitDisposition::Complete(status);
        }
        if timeout == Some(0) {
            self.charge_nowait(thread);
            return WaitDisposition::Complete(STATUS_TIMEOUT);
        }

        // The chain: the object blocks in order, then the timer block when a timeout arms one,
        // circularly.
        let count = objects.len();
        for (index, &object) in objects.iter().enumerate() {
            let block = BlockId::multi(thread, index);
            *self.block_mut(block) = WaitBlock {
                link: Link::detached(),
                thread,
                object,
                next_block: BlockId::multi(thread, (index + 1) % count),
                key: if wait_all {
                    STATUS_SUCCESS
                } else {
                    NtStatus(index as u32)
                },
                wait_all,
            };
        }
        let first = BlockId::multi(thread, 0);
        self.thread_mut(thread).wait_block_head = Some(first);
        if let Some(interval) = timeout {
            let last = BlockId::multi(thread, count - 1);
            if !self.arm_timeout(thread, first, last, interval, stamp) {
                self.charge_nowait(thread);
                return WaitDisposition::Complete(STATUS_TIMEOUT);
            }
        }
        // Join every object's waiters at the tail.
        for (index, &object) in objects.iter().enumerate() {
            list::push_back(self, Waiters(object), BlockId::multi(thread, index));
        }
        self.park(thread, reason, mode, alertable, stamp);
        WaitDisposition::Yield
    }
}
