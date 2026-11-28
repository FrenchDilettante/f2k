//! Priority boosts: the wake boost (KiUnwaitThread's), the round-trip boost, and the balance-set
//! manager's boost of ready threads starved of the processor.

use super::{
    tick_count,
    Dispatcher,
    ReadyQueue,
    READY_WITHOUT_RUNNING,
    THREAD_READY_LIMIT,
    THREAD_SCAN_LIMIT,
};
use crate::sched::list::Cursor;
use crate::sched::thread::{ThreadId, ThreadState};
use crate::sched::{REALTIME_BASE, ROUND_TRIP_LIMIT, TIME_CRITICAL_CEILING};

impl Dispatcher {
    /// Boost `thread` for a wake: base plus `increment`, capped below the realtime band, applied
    /// only when above the current priority, with no decay debt outstanding and the thread below
    /// the realtime band; an applied boost replenishes the quantum. The disable-boost policy is the
    /// wait-exit path's gate, not consulted here.
    pub fn boost(&mut self, thread: impl Into<ThreadId>, increment: i8) {
        let thread = thread.into();
        let record = self.thread_mut(thread);
        if record.priority >= REALTIME_BASE || record.priority_decrement != 0 {
            return;
        }
        let mut new = record.base_priority + increment;
        if new > record.priority {
            if new >= REALTIME_BASE {
                new = REALTIME_BASE - 1;
            }
            let thread_quantum = record.thread_quantum();
            record.set_quantum(thread_quantum);
            self.apply_priority(thread, new);
        }
    }

    /// Boost `thread` for the end of its wait (KiUnwaitThread's boost): [`Dispatcher::boost`] by
    /// the wake's `increment` plus its process's foreground boost (PsPrioritySeparation while the
    /// process is in the foreground, 0 otherwise; see `crate::process::foreground`). Windows 2000
    /// adds the foreground boost at every wait's end, whatever ended it (a timeout's, increment 0,
    /// too), and only then compares with the current priority.
    pub fn wake_boost(&mut self, thread: impl Into<ThreadId>, increment: i8) {
        let thread = thread.into();
        let foreground = self.thread(thread).process().foreground_boost;
        self.boost(thread, increment + foreground);
    }

    /// Boost the running thread to the time-critical ceiling and keep it there for a fixed number
    /// of round trips: while the boost is in effect, each call renews the doubled quantum and
    /// counts down; when the count runs out, the thread drops back to its base priority through the
    /// full set-priority form and the boost is immediately retried. A thread already at or above
    /// the ceiling is never boosted.
    pub fn boost_current_round_trip(&mut self) {
        let thread = self
            .current()
            .expect("round-trip boost without a running thread");
        loop {
            let record = self.thread_mut(thread);
            let thread_quantum = record.thread_quantum();
            if record.priority_decrement == 0 && record.priority < TIME_CRITICAL_CEILING {
                record.priority_decrement = TIME_CRITICAL_CEILING - record.base_priority;
                record.decrement_count = ROUND_TRIP_LIMIT;
                record.priority = TIME_CRITICAL_CEILING;
                record.set_quantum(thread_quantum * 2);
                return;
            }
            if record.priority_decrement == 0 {
                return;
            }
            record.decrement_count -= 1;
            if record.decrement_count > 0 {
                record.set_quantum(thread_quantum * 2);
                return;
            }
            // Count exhausted: drop to base through the full form (quantum replenished, decay
            // cleared), then retry.
            let base = record.base_priority;
            self.set_priority(thread, base);
        }
    }

    /// The balance-set boost, applied to a ready-too-long thread the caller has already unlinked
    /// from its ready queue: raise it to the top of the variable band with a doubled quantum — the
    /// one place the quantum doubles — and re-ready it. The decay debt records how far the thread
    /// will fall back on its next decay.
    pub fn balance_boost(&mut self, thread: impl Into<ThreadId>) {
        let thread = thread.into();
        let record = self.thread(thread);
        debug_assert!(
            record.state != ThreadState::Ready
                || record.parked_on_process
                || !record.ready_link.is_linked(),
            "balance boost on a still-queued thread"
        );
        let record = self.thread_mut(thread);
        let boost_priority = REALTIME_BASE - 1;
        record.priority_decrement += boost_priority - record.priority;
        record.decrement_count = ROUND_TRIP_LIMIT;
        record.priority = boost_priority;
        let thread_quantum = record.thread_quantum();
        record.set_quantum(thread_quantum * 2);
        self.make_ready(thread);
    }

    /// The balance-set scan, once a second (the platform's balance-set manager): a thread that has
    /// sat ready without running for [`READY_WITHOUT_RUNNING`] ticks — starved by higher-priority
    /// work — takes the balance boost and runs. The scan covers the variable levels below the
    /// boost level, starting where the previous scan stopped; it examines at most
    /// [`THREAD_SCAN_LIMIT`] threads and boosts at most [`THREAD_READY_LIMIT`]. Returns how many it
    /// boosted.
    pub fn scan_ready_queues(&mut self) -> usize {
        let tick = tick_count();
        let top = REALTIME_BASE - 2;
        let mut level = self.scan_level.clamp(1, top);
        let (mut examined, mut boosted) = (0, 0);
        for _ in 0..top {
            if self.ready_summary & (1 << level as u32) != 0 {
                // The walk reads each next entry before the current one may be unlinked.
                let mut cursor = Cursor::front(self, ReadyQueue(level as u8));
                while examined < THREAD_SCAN_LIMIT && boosted < THREAD_READY_LIMIT {
                    let Some(thread) = cursor.next(self) else {
                        break;
                    };
                    examined += 1;
                    if tick.wrapping_sub(self.thread(thread).wait_time) >= READY_WITHOUT_RUNNING {
                        self.dequeue(thread, level);
                        self.balance_boost(thread);
                        boosted += 1;
                    }
                }
            }
            if examined >= THREAD_SCAN_LIMIT || boosted >= THREAD_READY_LIMIT {
                break;
            }
            level = if level == top { 1 } else { level + 1 };
        }
        self.scan_level = level;
        boosted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::dispatcher::rig::{id_of, run};
    use crate::sched::dispatcher::set_test_ticks;
    use crate::sched::testkit::{dispatcher, process, thread};

    // --- The wake boost ---------------------------------------------------

    /// A boost applies base plus increment when that exceeds the current priority, and replenishes
    /// the quantum.
    #[test]
    fn a_boost_raises_and_replenishes() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.base_priority = 8;
        t.priority = 8;
        t.set_quantum(1);

        d.boost(t, 2);
        assert_eq!(t.priority(), 10);
        assert_eq!(t.quantum(), 6);
    }

    /// The wait-end boost outside a wait (the creator's LPC-reply wake at thread creation): the
    /// increment plus the process's foreground boost, the background's increment alone.
    #[test]
    fn a_wake_boost_adds_the_foreground_boost() {
        let mut d = dispatcher();
        let foreground = process(8);
        unsafe { (*foreground).set_foreground_boost(2) };
        let t = thread(foreground);
        d.wake_boost(t, 1);
        assert_eq!(t.priority(), 11);
        let u = thread(process(8));
        d.wake_boost(u, 1);
        assert_eq!(u.priority(), 9);
    }

    /// A boost is capped below the realtime band; the cap value is exact and the quantum resets
    /// even though the priority does not change.
    #[test]
    fn a_boost_caps_below_realtime() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.base_priority = 15;
        t.priority = 15;
        t.set_quantum(1);

        d.boost(t, 10);
        assert_eq!(t.priority(), 15, "25 capped at 15");
        assert_eq!(t.quantum(), 6, "the reset precedes the set");
    }

    /// A boost that does not exceed the current priority does not apply: idempotent while a boost
    /// is already in effect.
    #[test]
    fn a_boost_below_the_current_priority_does_not_apply() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.base_priority = 8;
        t.priority = 10;
        t.set_quantum(1);

        d.boost(t, 2);
        assert_eq!(t.priority(), 10);
        assert_eq!(t.quantum(), 1);
    }

    /// No boost while a decay debt is outstanding.
    #[test]
    fn a_boost_refuses_on_outstanding_decay() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.base_priority = 8;
        t.priority = 12;
        t.priority_decrement = 4;
        t.set_quantum(2);

        d.boost(t, 10);
        assert_eq!(t.priority(), 12);
        assert_eq!(t.priority_decrement(), 4);
        assert_eq!(t.quantum(), 2);
    }

    /// No boost at a realtime priority.
    #[test]
    fn a_boost_refuses_at_realtime() {
        let mut d = dispatcher();
        let p = process(24);
        let mut t = thread(p);
        t.base_priority = 24;
        t.priority = 24;
        t.set_quantum(2);

        d.boost(t, 10);
        assert_eq!(t.priority(), 24);
        assert_eq!(t.quantum(), 2);
    }

    /// A boost that raises the priority drives the full state machine: it preempts a lower running
    /// thread, or queues when it cannot.
    #[test]
    fn a_boost_drives_the_state_machine() {
        // Raised above the running thread: standby, the running thread marked preempted.
        let mut d = dispatcher();
        let p = process(8);
        let mut current = thread(p);
        current.priority = 12;
        run(d, current);
        let mut t = thread(p);
        t.base_priority = 8;
        t.priority = 8;
        d.make_ready(t);

        d.boost(t, 6);
        assert_eq!(t.priority(), 14);
        assert_eq!(t.state(), ThreadState::Standby);
        assert_eq!(d.next_thread(), id_of(t));
        assert!(current.preempted);

        // Raised below the running thread: queued at the tail of the new priority.
        let mut d = dispatcher();
        let p = process(8);
        let mut current = thread(p);
        current.priority = 15;
        run(d, current);
        let mut t = thread(p);
        t.base_priority = 8;
        t.priority = 8;
        d.make_ready(t);

        d.boost(t, 6);
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(d.ready_summary, 1 << 14);
        assert_eq!(d.find_ready(14), id_of(t));
    }

    /// The boost itself does not consult the thread's boost policy; that gate belongs to the
    /// wait-exit path.
    #[test]
    fn a_boost_ignores_the_boost_policy() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.base_priority = 8;
        t.priority = 8;
        t.set_quantum(1);
        t.disable_boost = true;

        d.boost(t, 2);
        assert_eq!(t.priority(), 10);
    }

    // --- The balance set and the round trip --------------------------------

    /// The balance-set boost: raised to the top of the variable band with a doubled quantum — the
    /// one place the quantum doubles — and re-readied.
    #[test]
    fn the_balance_boost_doubles_the_quantum() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 8;
        t.set_quantum(1);

        d.balance_boost(t);
        assert_eq!(t.priority_decrement(), 7, "the debt is the boost distance");
        assert_eq!(t.decrement_count(), 16);
        assert_eq!(t.priority(), 15);
        assert_eq!(t.quantum(), 12, "6 * 2: the doubled quantum");
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(d.find_ready(0), id_of(t));
    }

    /// The balance-set scan: a thread ready for the full threshold is boosted and preempts the
    /// spinner that starved it; one ready for less is left alone.
    #[test]
    fn the_scan_boosts_a_starved_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let mut hog = thread(p);
        hog.priority = 8;
        run(d, hog);
        set_test_ticks(1000);
        let mut starved = thread(p);
        starved.priority = 1;
        starved.base_priority = 1;
        d.make_ready(starved);
        assert_eq!(starved.wait_time(), 1000, "stamped as it queued");

        set_test_ticks(1000 + READY_WITHOUT_RUNNING - 1);
        assert_eq!(d.scan_ready_queues(), 0, "not starved long enough yet");
        set_test_ticks(1000 + READY_WITHOUT_RUNNING);
        assert_eq!(d.scan_ready_queues(), 1);
        assert_eq!(starved.priority(), REALTIME_BASE - 1);
        assert_eq!(
            d.next_thread(),
            id_of(starved),
            "the boost preempts the spinner"
        );
    }

    /// The round-trip boost: to the ceiling with a doubled quantum, renewed per round trip, and
    /// dropped to base (through the full form) when the count runs out — then immediately retried.
    #[test]
    fn the_round_trip_boost_renews_then_drops() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 8;
        run(d, t);
        t.set_quantum(1);

        d.boost_current_round_trip();
        assert_eq!(t.priority(), 14);
        assert_eq!(t.priority_decrement(), 6);
        assert_eq!(t.decrement_count(), 16);
        assert_eq!(t.quantum(), 12);

        d.boost_current_round_trip();
        assert_eq!(t.decrement_count(), 15);
        assert_eq!(t.quantum(), 12);

        // Run the count down to exhaustion: the drop replenishes and clears, then the boost is
        // retried.
        for _ in 0..15 {
            d.boost_current_round_trip();
        }
        assert_eq!(t.priority(), 14);
        assert_eq!(t.priority_decrement(), 6);
        assert_eq!(t.decrement_count(), 16);
        assert_eq!(t.quantum(), 12);
    }

    /// A thread at or above the ceiling is never round-trip boosted.
    #[test]
    fn the_round_trip_boost_refuses_at_the_ceiling() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 15;
        run(d, t);
        t.set_quantum(3);

        d.boost_current_round_trip();
        assert_eq!(t.priority(), 15);
        assert_eq!(t.quantum(), 3);
        assert_eq!(t.priority_decrement(), 0);
    }
}
