//! Timeouts: the wait's timer and its link in the timer table ([`crate::sched::timer`]), the arm
//! that closes a wait's chain through the timer block, the delay wait, the expiry entry the clock's
//! expiry work calls per due timer, and the LARGE_INTEGER due-time conversions. Due times are
//! wrap-safe unsigned arithmetic: the longest relative interval wraps to the far future, not the
//! past.

use super::{
    test_alert,
    BlockId,
    ClockStamp,
    WaitDisposition,
    WaitKind,
    WaitMode,
    WaitReason,
    Waitable,
    WaitableId,
    Waiters,
    TIMER_WAKE_INCREMENT,
};
use crate::sched::apc::ApcId;
use crate::sched::dispatcher::Dispatcher;
use crate::sched::list::{self, Link};
use crate::sched::thread::ThreadId;
use crate::sched::timer::{TimerId, TimerList};
use crate::sched::REALTIME_BASE;
use crate::status::{NtStatus, STATUS_SUCCESS, STATUS_TIMEOUT};

/// A wait's timer: the record the timeout machinery inserts, removes, and expires. Each thread owns
/// one for its wait timeouts; a waitable timer is one with a period and an APC.
#[repr(C)]
pub struct Timer {
    /// The timer as a waitable object: expiry signals it and satisfies its waiters.
    pub(crate) waitable: Waitable,
    /// The due time the timer carries while held, a clock reading (100 ns units) compared as an
    /// unsigned value — the largest dues read as far future, not past.
    pub(crate) due_time: u64,
    /// Whether the timer table currently holds the timer.
    pub(crate) inserted: bool,
    /// The timer-table membership: the bucket list while held, the expiry walk's collection list
    /// mid-walk — a timer is on exactly one at a time.
    pub(crate) link: Link<TimerList>,
    /// The period a periodic timer re-arms by at each expiry (100 ns units); zero for a one-shot.
    /// A thread's wait timer is always a one-shot.
    pub(crate) period: u64,
    /// The APC queued at each expiry, or none: a waitable timer's completion routine (see
    /// [`crate::sched::waitable_timer`]).
    pub(crate) apc: Option<ApcId>,
}

impl Timer {
    /// A fresh timer of `kind` (one of the two timer kinds), uninserted and unsignaled, its header
    /// the database record `id` (a thread's wait timer, or a waitable timer).
    pub const fn with_id(kind: WaitKind, id: WaitableId) -> Self {
        Timer {
            waitable: Waitable::with_id(kind, 0, id),
            due_time: 0,
            inserted: false,
            link: Link::detached(),
            period: 0,
            apc: None,
        }
    }

    /// The timer's name in the table.
    pub fn id(&self) -> TimerId {
        match self.waitable.id() {
            WaitableId::ThreadTimer(thread) => TimerId::Thread(thread),
            WaitableId::Timer(index) => TimerId::Waitable(index),
            other => unreachable!("a timer's header is a timer record's, not {other:?}"),
        }
    }

    /// The recorded due time, in 100 ns units.
    pub fn due_time(&self) -> u64 {
        self.due_time
    }

    /// Whether the table currently holds the timer.
    pub fn inserted(&self) -> bool {
        self.inserted
    }
}

impl Dispatcher {
    /// The delay wait: park `thread` on its own timer for `interval` (100 ns units, relative — or
    /// negative, an absolute due already past) — the sleep shape. The chain is the timer block
    /// alone, so the expiry is the only possible wake. An interval already past never parks: a
    /// boosted thread drops to its base priority, is readied with a fresh quantum when an
    /// equal-priority thread can take over, and the caller yields; with nobody to take over the
    /// delay completes at once.
    pub fn delay(
        &mut self,
        thread: impl Into<ThreadId>,
        mode: WaitMode,
        alertable: bool,
        interval: i64,
        stamp: ClockStamp,
    ) -> WaitDisposition {
        let thread = thread.into();
        self.thread_mut(thread).wait_status = STATUS_SUCCESS;
        // An alertable delay with user APCs queued completes at once, for their delivery.
        if let Some(status) = test_alert(self.thread_mut(thread), mode, alertable) {
            return WaitDisposition::Complete(status);
        }
        let block = BlockId::timer(thread);
        self.thread_mut(thread).wait_block_head = Some(block);
        // The wrap-safe due: the longest relative interval wraps to the far side of the clock, a
        // far future — not a past.
        if !self.arm_timeout(thread, block, block, interval, stamp) {
            // Already past: never a wait state. Drop a boosted variable thread to its base — the
            // drop itself may select a replacement — then try to hand the processor to an equal if
            // nobody was selected.
            let record = self.thread_mut(thread);
            let base = record.base_priority;
            if record.priority < REALTIME_BASE && record.priority != base {
                record.priority_decrement = 0;
                self.apply_priority(thread, base);
            }
            if self.next_thread().is_none() {
                self.standby_from_ready(self.thread(thread).priority);
            }
            if self.next_thread().is_some() {
                let record = self.thread_mut(thread);
                record.preempted = false;
                let thread_quantum = record.thread_quantum();
                record.set_quantum(thread_quantum);
                self.make_ready(thread);
                return WaitDisposition::Yield;
            }
            return WaitDisposition::Complete(STATUS_SUCCESS);
        }
        self.park(thread, WaitReason::DelayExecution, mode, alertable, stamp);
        WaitDisposition::Yield
    }

    /// Close a wait's chain through `thread`'s timer block and arm its timeout: `last`'s next block
    /// is the timer block and the timer block's is `first` (the timer block alone, for a delay,
    /// closes on itself), the timer block parks on the thread's own timer, and the timer is
    /// inserted at `interval` from the stamp's interrupt time (wrap-safe). False when that due
    /// time is already past: the timer block leaves the timer's waiters again and nothing is
    /// armed.
    pub(super) fn arm_timeout(
        &mut self,
        thread: ThreadId,
        first: BlockId,
        last: BlockId,
        interval: i64,
        stamp: ClockStamp,
    ) -> bool {
        let timer_block = BlockId::timer(thread);
        self.block_mut(last).next_block = timer_block;
        self.block_mut(timer_block).next_block = first;
        let timer = Waiters(WaitableId::ThreadTimer(thread));
        list::push_back(self, timer, timer_block);
        let due = stamp.interrupt_time.wrapping_add(interval as u64);
        if !self.insert_timer(TimerId::Thread(thread), due, stamp.interrupt_time) {
            list::remove(self, timer, timer_block);
            return false;
        }
        true
    }

    /// The delay's resume-side conversion: a sleep that timed out is a successful sleep. The
    /// thread's wait status carries the timeout; the delay completes as success.
    pub fn delay_completed(status: NtStatus) -> NtStatus {
        if status == STATUS_TIMEOUT {
            STATUS_SUCCESS
        } else {
            status
        }
    }

    /// Expire `timer`: signal it and satisfy its waiters with no priority increment — what the
    /// clock's expiry work does per due timer, in the order its walk collected them. A timer an
    /// earlier wake already cancelled expires as a no-op.
    pub fn expire_timer(&mut self, timer: TimerId) {
        if self.timer(timer).inserted {
            self.remove_timer(timer);
        }
        self.timer_mut(timer).waitable.get_mut().signal_state = 1;
        self.satisfy_waiters(timer.waitable(), TIMER_WAKE_INCREMENT);
    }
}

/// A LARGE_INTEGER due time (a timer's) on the timer table's clock: negative values are an
/// interval from `now`, the interrupt time; positive ones an absolute system time, which is its
/// distance from `wall`, the wall clock's reading at `now` (a FILETIME), from `now` — the table
/// knows one clock, whatever the system time's slew. An absolute time already past is due now.
pub fn due_time(value: i64, now: u64, wall: u64) -> u64 {
    if value < 0 {
        now.wrapping_add(value.unsigned_abs())
    } else {
        now + (value as u64).saturating_sub(wall)
    }
}

/// A wait's or a delay's LARGE_INTEGER timeout as the interval from now the entries arm with:
/// negative values are relative already; positive ones an absolute system time, as its distance
/// from `wall`, the wall clock's reading (a FILETIME). An absolute time already past is no interval
/// at all, the wait completing at once however far past it lies (a difference taken modulo 2^64
/// would read a time older than the uptime as the far future). The longest relative interval,
/// i64::MIN, stays the far future the entries' wrap-safe due arithmetic makes it.
pub fn wait_interval(value: i64, wall: u64) -> i64 {
    if value <= 0 {
        value.wrapping_neg()
    } else {
        // At most value itself, so within i64.
        (value as u64).saturating_sub(wall) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::event::{EventKind, EVENT_WAKE_INCREMENT};
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;
    use crate::sched::wait::rig::*;
    use crate::sched::wait::{due_time, wait_interval};

    /// A timer's due time on the one clock: a relative one from interrupt time; an absolute
    /// one (a system time) as its distance from the wall clock's reading, from interrupt time too,
    /// whatever lies between the two clocks; an absolute one already past due at once.
    #[test]
    fn a_due_time_is_on_interrupt_time() {
        let (now, wall) = (5_000_000, 126_256_467_067_890_000);
        assert_eq!(due_time(-1_000_000, now, wall), 6_000_000);
        assert_eq!(due_time(wall as i64 + 2_000_000, now, wall), 7_000_000);
        assert_eq!(due_time(wall as i64 - 1, now, wall), now);
        assert_eq!(due_time(1, now, wall), now);
    }

    /// A wait's timeout as an interval: relative values as they are; an absolute time ahead as its
    /// distance; an absolute time past, by a second or by more than the uptime, as no interval,
    /// which the arm refuses as due (it used to wrap to about 2^64, a wait for good).
    #[test]
    fn a_past_absolute_timeout_is_no_interval() {
        let wall = 126_256_467_067_890_000;
        assert_eq!(wait_interval(-1_000_000, wall), 1_000_000);
        assert_eq!(wait_interval(0, wall), 0);
        assert_eq!(wait_interval(i64::MIN, wall), i64::MIN);
        assert_eq!(wait_interval(wall as i64 + 2_000_000, wall), 2_000_000);
        assert_eq!(wait_interval(wall as i64, wall), 0);
        assert_eq!(wait_interval(wall as i64 - 10_000_000, wall), 0);
        assert_eq!(wait_interval(1, wall), 0);
        assert_eq!(wait_interval(i64::MAX, 0), i64::MAX);
        let now = 5_000_000u64;
        assert!(now.wrapping_add(wait_interval(1, wall) as u64) <= now);
    }

    /// Due times come from the clock reading the caller took: due = now + interval, carried by the
    /// timer with the inserted mark. An already-past due is refused.
    #[test]
    fn due_times_come_from_the_clock_reading() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Notification, false);

        match d.wait_single(
            t,
            ev,
            WaitReason::Executive,
            WaitMode::Kernel,
            false,
            Some(2_000),
            stamp(5_000, 3),
        ) {
            WaitDisposition::Yield => {}
            _ => panic!("expected the wait to park the thread"),
        }
        assert_eq!(t.timer.due_time(), 7_000);
        assert!(t.timer.inserted());
        assert_eq!(d.audit_waits(), Ok(()));

        // The refused arm: an absolute due already past — unsignaled and unheld.
        let t2 = thread(p);
        assert_eq!(
            d.wait_single(
                t2,
                ev,
                WaitReason::Executive,
                WaitMode::Kernel,
                false,
                Some(-1),
                stamp(5_000, 3)
            ),
            complete(STATUS_TIMEOUT)
        );
        assert!(!t2.timer.inserted());
        assert_eq!(t2.timer.waitable.signal_state(), 0);
    }

    /// Expiry through the seam entry: the timer signals, the walk unwakes the waiter with the
    /// planted timeout status and no boost, and the whole wait unwinds — the object block leaves
    /// the event too.
    #[test]
    fn expiry_delivers_the_timeout_through_the_seam() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Notification, false);

        block_on(d, t, ev, Some(1_000_000));
        d.expire_timer(t.timer.id());

        assert_eq!(t.timer.waitable.signal_state(), 1);
        assert_eq!(t.wait_status(), STATUS_TIMEOUT);
        assert_eq!(t.state(), ThreadState::Ready);
        assert!(waiters(ev).is_empty());
        assert!(!t.timer.inserted());
        assert_eq!(t.priority(), 8, "the expiry grants no wake boost");
        assert_eq!(t.quantum(), 5);
        assert_eq!(d.audit_waits(), Ok(()));
    }

    /// A wake beats its expiry: the signal-side unwait cancels the timer, and the late expiry finds
    /// empty lists — a thread is never unwoken twice for one wait.
    #[test]
    fn a_wake_cancels_the_timer_and_the_late_expiry_is_a_no_op() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Notification, false);

        block_on(d, t, ev, Some(1_000_000));
        d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
        assert_eq!(t.wait_status(), STATUS_SUCCESS);
        assert!(!t.timer.inserted());

        d.expire_timer(t.timer.id());
        assert_eq!(
            t.wait_status(),
            STATUS_SUCCESS,
            "the loser of the race finds empty lists"
        );
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(d.audit_waits(), Ok(()));
    }

    /// An expiry beats its wake: the timeout wins, the object block unlinks, and the later set
    /// finds nobody — it only writes the signal.
    #[test]
    fn an_expiry_wins_and_the_late_set_finds_nobody() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        let ev = event(EventKind::Notification, false);

        block_on(d, t, ev, Some(1_000_000));
        d.expire_timer(t.timer.id());
        assert_eq!(t.wait_status(), STATUS_TIMEOUT);

        assert_eq!(d.set_event(ev.id(), EVENT_WAKE_INCREMENT), 0);
        assert_eq!(ev.signal_state(), 1, "the late set only writes the signal");
        assert_eq!(t.wait_status(), STATUS_TIMEOUT);
        assert_eq!(t.state(), ThreadState::Ready);
    }

    /// The delay wait: the chain is the timer block alone, the wake is the expiry, and a sleep that
    /// timed out completes as a success. An already-expired delay never parks: it drops a boosted
    /// thread to its base and hands the processor to an equal, or completes at once with nobody to
    /// take over.
    #[test]
    fn the_delay_wait_blocks_on_the_timer_alone() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        t.priority = 11;

        match d.delay(t, WaitMode::User, false, 1_000_000, stamp(100, 1)) {
            WaitDisposition::Yield => {}
            _ => panic!("expected the delay to park the thread"),
        }
        assert_eq!(t.state(), ThreadState::Waiting);
        assert_eq!(t.wait_reason(), WaitReason::DelayExecution);
        assert_eq!(t.wait_block_head, Some(BlockId::timer(t.id())));
        assert_eq!(
            d.block(BlockId::timer(t.id())).next_block,
            BlockId::timer(t.id())
        );
        assert!(t.timer.inserted());
        assert_eq!(t.timer.due_time(), 100 + 1_000_000);

        d.expire_timer(t.timer.id());
        assert_eq!(t.wait_status(), STATUS_TIMEOUT);
        assert_eq!(Dispatcher::delay_completed(t.wait_status()), STATUS_SUCCESS);
    }

    /// The delay's yield arm: already expired, never a wait state.
    #[test]
    fn an_expired_delay_yields_the_processor() {
        // Nobody to take over: completes at once, boosted thread dropped to its base, no wait state
        // consumed.
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        t.priority = 11;
        assert_eq!(
            d.delay(t, WaitMode::Kernel, false, -1, stamp(100, 1)),
            complete(STATUS_SUCCESS)
        );
        assert_eq!(
            t.priority(),
            8,
            "the yield drops a boosted thread to its base"
        );
        assert_eq!(t.state(), ThreadState::Running);
        assert!(!t.timer.inserted());
        assert_eq!(d.audit_waits(), Ok(()));

        // An equal ready to take over: the current thread is readied with a fresh quantum and the
        // delay yields.
        let mut d2 = dispatcher();
        let p2 = process(8);
        let mut t2 = thread(p2);
        run(d2, t2);
        t2.priority = 11;
        t2.set_quantum(2);
        let other = thread(p2);
        d2.make_ready(other);

        match d2.delay(t2, WaitMode::Kernel, false, -1, stamp(100, 1)) {
            WaitDisposition::Yield => {}
            _ => panic!("expected the expired delay to yield"),
        }
        assert_eq!(t2.priority(), 8);
        assert_eq!(t2.state(), ThreadState::Ready);
        assert!(!t2.preempted);
        assert_eq!(t2.quantum(), 6, "the yielding thread takes a fresh quantum");
        assert_eq!(d2.next_thread(), some_id(other));
    }
}
