//! The ready queues (Windows 2000's KiReadyThread, KiFindReadyThread, KiSelectNextThread):
//! readying a thread, selecting the next one, and the standby slot.

use super::{tick_count, Dispatcher, ReadyQueue};
use crate::sched::list;
use crate::sched::thread::{ThreadId, ThreadState};
use crate::sched::HIGHEST_PRIORITY;

impl Dispatcher {
    /// Select the highest-priority ready thread at or above `floor`, unlinking it from its queue.
    /// None if no thread qualifies.
    pub fn find_ready(&mut self, floor: i8) -> Option<ThreadId> {
        debug_assert!((0..=HIGHEST_PRIORITY).contains(&floor));
        let mask = !((1u32 << floor as u32).wrapping_sub(1));
        let set = mask & self.ready_summary;
        if set == 0 {
            return None;
        }
        // The highest set bit names the queue; the summary keeps it non-empty.
        let level = HIGHEST_PRIORITY - set.leading_zeros() as i8;
        let queue = ReadyQueue(level as u8);
        let thread = list::pop_front(self, queue).expect("a summary bit names a non-empty queue");
        if list::is_empty(self, queue) {
            self.ready_summary &= !(1 << level as u32);
        }
        Some(thread)
    }

    /// Make `thread` runnable: give it the processor if it can take it, else queue it.
    ///
    /// The taking order: an idle processor first; then the Standby slot; then the Running thread —
    /// strictly higher priority wins, equals never preempt. A thread pushed off the processor (or
    /// out of the standby slot) is marked preempted and re-readied through this same path, which
    /// puts it at the head of its queue; a thread that merely became runnable queues at the tail.
    pub fn make_ready(&mut self, thread: impl Into<ThreadId>) {
        let mut thread = thread.into();
        let record = self.thread(thread);
        assert!(
            !(record.state == ThreadState::Waiting && record.wait_block_head.is_some()),
            "a waiting thread is readied only through the wait exit"
        );
        loop {
            let record = self.thread_mut(thread);
            let preempted = core::mem::replace(&mut record.preempted, false);
            let priority = record.priority;

            if self.processor_idle {
                self.processor_idle = false;
                self.set_next(Some(thread));
                self.thread_mut(thread).state = ThreadState::Standby;
                return;
            }

            if let Some(standby) = self.next_thread() {
                if priority > self.thread(standby).priority {
                    self.thread_mut(standby).preempted = true;
                    self.set_next(Some(thread));
                    self.thread_mut(thread).state = ThreadState::Standby;
                    thread = standby;
                    continue;
                }
            } else if let Some(current) = self.current() {
                // No standby thread: try the running thread. None (the processor is between
                // threads) counts as non-preemptable.
                if priority > self.thread(current).priority {
                    self.thread_mut(current).preempted = true;
                    self.set_next(Some(thread));
                    self.thread_mut(thread).state = ThreadState::Standby;
                    // The running processor is this one, which redispatches when it lowers below
                    // the dispatch level (the standby slot is read there). Phase 4: a thread
                    // readied for another processor's standby slot sends that processor the
                    // redispatch request, KiReadyThread's KiRequestDispatchInterrupt to its
                    // number (an IPI; multicore.md's phase-4 list).
                    return;
                }
            }

            // Nobody to preempt: queue by priority, stamped with the tick it joins at.
            let tick = tick_count();
            let record = self.thread_mut(thread);
            record.state = ThreadState::Ready;
            record.wait_time = tick;
            let queue = ReadyQueue(priority as u8);
            if preempted {
                list::push_front(self, queue, thread);
            } else {
                list::push_back(self, queue, thread);
            }
            self.ready_summary |= 1 << priority as u32;
            return;
        }
    }

    /// The thread the processor runs next: a pending Standby thread first, else the
    /// highest-priority ready thread, else the idle thread (with the processor marked idle so the
    /// next readied thread takes it immediately). None only before the boot installs the idle
    /// thread. The returned thread's state is the caller's to set — the context switch flips
    /// Standby to Running.
    pub fn select_next(&mut self) -> Option<ThreadId> {
        if let Some(selected) = self.next_thread() {
            self.set_next(None);
            return Some(selected);
        }
        let selected = self.find_ready(0);
        if selected.is_none() {
            self.processor_idle = true;
            return self.idle_thread();
        }
        selected
    }

    /// Take a Ready `thread` off its queue at `level`, clearing the level's summary bit when the
    /// queue empties.
    pub(super) fn dequeue(&mut self, thread: ThreadId, level: i8) {
        let queue = ReadyQueue(level as u8);
        list::remove(self, queue, thread);
        if list::is_empty(self, queue) {
            self.ready_summary &= !(1 << level as u32);
        }
    }

    /// Select a ready thread of `priority` into the standby slot: the round-robin step the quantum
    /// end and the no-wait yield share. Does nothing while a standby thread is already pending;
    /// returns whether one was installed.
    pub fn standby_from_ready(&mut self, priority: i8) -> bool {
        if self.next_thread().is_some() {
            return false;
        }
        let Some(found) = self.find_ready(priority) else {
            return false;
        };
        self.thread_mut(found).state = ThreadState::Standby;
        self.set_next(Some(found));
        true
    }
}

#[cfg(test)]
mod tests {
    use crate::sched::dispatcher::rig::{id_of, run, standby};
    use crate::sched::dispatcher::slots;
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;

    // --- Insertion and selection ------------------------------------------

    /// Selection takes the highest non-empty queue; the taken thread's queue bit clears and lower
    /// bits survive.
    #[test]
    fn selection_picks_the_highest_queue() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t8 = thread(p);
        t8.priority = 8;
        let mut t12 = thread(p);
        t12.priority = 12;

        d.make_ready(t8);
        d.make_ready(t12);
        assert_eq!(d.ready_summary, (1 << 8) | (1 << 12));

        let got = d.find_ready(0);
        assert_eq!(got, id_of(t12));
        assert_eq!(t12.state(), ThreadState::Ready);
        assert_eq!(d.ready_summary, 1 << 8, "bit 12 clears, bit 8 survives");
        assert_eq!(d.audit(), Ok(()));
    }

    /// The floor masks lower queues: a thread below it is invisible.
    #[test]
    fn selection_floor_masks_lower_queues() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t8 = thread(p);
        t8.priority = 8;
        let mut t12 = thread(p);
        t12.priority = 12;
        d.make_ready(t8);
        d.make_ready(t12);

        assert_eq!(d.find_ready(9), id_of(t12));
        assert!(d.find_ready(13).is_none());
        // The floor scan took t12 (queued at or above the floor); the failed scan took nothing.
        assert_eq!(d.ready_summary, 1 << 8);
    }

    /// An empty summary selects nothing.
    #[test]
    fn selection_from_empty_selects_nothing() {
        let mut d = dispatcher();
        assert!(d.find_ready(0).is_none());
    }

    /// Within one priority, selection is first-in, first-out.
    #[test]
    fn selection_is_fifo_within_a_priority() {
        let mut d = dispatcher();
        let p = process(8);
        let t1 = thread(p);
        let t2 = thread(p);
        let t3 = thread(p);
        d.make_ready(t1);
        d.make_ready(t2);
        d.make_ready(t3);

        assert_eq!(d.find_ready(0), id_of(t1));
        assert_eq!(d.find_ready(0), id_of(t2));
        assert_eq!(d.find_ready(0), id_of(t3));
        assert!(d.find_ready(0).is_none());
        assert_eq!(d.ready_summary, 0);
    }

    /// A thread that merely became runnable queues at the tail.
    #[test]
    fn fresh_thread_queues_at_the_tail() {
        let mut d = dispatcher();
        let p = process(8);
        let t1 = thread(p);
        let t2 = thread(p);
        d.make_ready(t1);
        d.make_ready(t2);

        assert_eq!(t1.state(), ThreadState::Ready);
        assert_eq!(t2.state(), ThreadState::Ready);
        assert_eq!(d.find_ready(0), id_of(t1), "t1 queued first runs first");
        assert_eq!(d.ready_summary, 1 << 8);
    }

    /// A preempted thread requeues at the head, ahead of threads queued at the same priority before
    /// it.
    #[test]
    fn preempted_thread_requeues_at_the_head() {
        let mut d = dispatcher();
        let p = process(8);
        let mut witness = thread(p);
        witness.priority = 12;
        d.make_ready(witness);

        let mut t = thread(p);
        t.priority = 12;
        t.preempted = true;
        d.make_ready(t);

        assert_eq!(
            d.find_ready(12),
            id_of(t),
            "the preempted thread is ahead of the witness"
        );
        assert_eq!(d.find_ready(12), id_of(witness));
        assert!(!t.preempted, "the flag is consumed by the insertion");
        assert_eq!(d.ready_summary, 0);
    }

    /// Draining a queue clears its bit; higher bits survive.
    #[test]
    fn draining_a_queue_clears_its_bit() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t8 = thread(p);
        t8.priority = 8;
        let mut t9 = thread(p);
        t9.priority = 9;
        d.make_ready(t8);
        d.make_ready(t9);

        assert_eq!(d.find_ready(0), id_of(t9));
        assert_eq!(d.ready_summary, 1 << 8);
        assert_eq!(d.find_ready(0), id_of(t8));
        assert_eq!(d.ready_summary, 0);
        assert_eq!(d.audit(), Ok(()));
    }

    /// The summary invariant is an auditable property, and a manual corruption is caught.
    #[test]
    fn the_summary_tracks_the_queues() {
        let mut d = dispatcher();
        let p = process(8);
        let mut a = thread(p);
        a.priority = 5;
        let mut b = thread(p);
        b.priority = 20;
        d.make_ready(a);
        d.make_ready(b);
        assert_eq!(d.audit(), Ok(()));

        d.ready_summary |= 1 << 7;
        assert!(d.audit().is_err());
    }

    // --- Ready transitions ------------------------------------------------

    /// A readied thread on an idle processor takes it immediately: standby, and the idle flag
    /// clears.
    #[test]
    fn a_readied_thread_takes_an_idle_processor() {
        let mut d = dispatcher();
        let p = process(8);
        let idle = thread(p);
        d.install_idle_thread(idle.id());
        assert!(d.processor_idle);

        let mut t = thread(p);
        t.priority = 8;
        d.make_ready(t);
        assert_eq!(t.state(), ThreadState::Standby);
        assert_eq!(d.next_thread(), id_of(t));
        assert!(!d.processor_idle);
        assert_eq!(d.ready_summary, 0, "never queued");
    }

    /// A higher-priority arrival displaces the standby thread: the arrival becomes standby, the
    /// displaced thread is marked preempted and requeues at the head.
    #[test]
    fn an_arrival_displaces_the_standby_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let mut witness = thread(p);
        witness.priority = 12;
        d.make_ready(witness);

        let mut standby_t = thread(p);
        standby_t.priority = 12;
        standby(d, standby_t);

        let mut arrival = thread(p);
        arrival.priority = 14;
        d.make_ready(arrival);

        assert_eq!(arrival.state(), ThreadState::Standby);
        assert_eq!(d.next_thread(), id_of(arrival));
        assert_eq!(standby_t.state(), ThreadState::Ready);
        assert!(!standby_t.preempted, "consumed by the requeue");
        assert_eq!(
            d.find_ready(12),
            id_of(standby_t),
            "the displaced thread requeued at the head, ahead of the witness"
        );
        assert_eq!(d.find_ready(12), id_of(witness));
    }

    /// A higher-priority arrival preempts the running thread: the arrival becomes standby and the
    /// running thread is marked preempted (still Running until the context switch).
    #[test]
    fn an_arrival_preempts_the_running_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let mut current = thread(p);
        current.priority = 12;
        run(d, current);

        let mut arrival = thread(p);
        arrival.priority = 14;
        d.make_ready(arrival);

        assert_eq!(arrival.state(), ThreadState::Standby);
        assert_eq!(d.next_thread(), id_of(arrival));
        assert!(current.preempted);
        assert_eq!(current.state(), ThreadState::Running);
        assert_eq!(d.ready_summary, 0);
    }

    /// An equal-priority arrival never preempts: it queues.
    #[test]
    fn an_equal_arrival_never_preempts() {
        let mut d = dispatcher();
        let p = process(8);
        let mut current = thread(p);
        current.priority = 12;
        run(d, current);

        let mut arrival = thread(p);
        arrival.priority = 12;
        d.make_ready(arrival);

        assert_eq!(arrival.state(), ThreadState::Ready);
        assert!(d.next_thread().is_none());
        assert!(!current.preempted);
        assert_eq!(d.ready_summary, 1 << 12);
    }

    /// select_next consumes a pending standby thread first.
    #[test]
    fn select_next_consumes_the_standby_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        standby(d, t);

        assert_eq!(d.select_next(), id_of(t));
        assert!(d.next_thread().is_none());
        assert_eq!(
            t.state(),
            ThreadState::Standby,
            "the switch flips the state"
        );
    }

    /// With nothing pending, select_next scans the queues.
    #[test]
    fn select_next_scans_the_queues() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        d.make_ready(t);
        assert_eq!(d.select_next(), id_of(t));
        assert_eq!(t.state(), ThreadState::Ready);
    }

    /// With nothing runnable at all, select_next falls back to the idle thread and marks the
    /// processor idle.
    #[test]
    fn select_next_falls_back_to_the_idle_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let idle = thread(p);
        slots().set_idle(id_of(idle));

        assert_eq!(d.select_next(), id_of(idle));
        assert!(d.processor_idle);
    }

    /// The standby round-robin step, shared by the quantum end and the no-wait yield: an
    /// equal-priority ready thread takes the empty standby slot; a pending standby or an empty
    /// queue leaves it alone.
    #[test]
    fn standby_from_ready_installs_an_equal() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 8;
        d.make_ready(t);

        assert!(d.standby_from_ready(8), "an equal is found and installed");
        assert_eq!(d.next_thread(), id_of(t));
        assert_eq!(t.state(), ThreadState::Standby);

        // A pending standby blocks the install.
        let mut other = thread(p);
        other.priority = 8;
        d.make_ready(other);
        assert!(!d.standby_from_ready(8));
        assert_eq!(
            d.next_thread(),
            id_of(t),
            "the pending standby is left alone"
        );

        // An empty queue installs nobody.
        assert!(!d.standby_from_ready(12));
    }

    /// B2: making a thread ready at strictly higher priority than the running thread requests the
    /// processor; an equal arrival never does — round-robin among equals happens only at quantum
    /// end.
    #[test]
    fn a_strictly_higher_arrival_requests_and_an_equal_does_not() {
        let mut d = dispatcher();
        let p = process(8);
        let main = thread(p);
        run(d, main);

        let mut higher = thread(p);
        higher.priority = 10;
        higher.base_priority = 10;
        d.make_ready(higher);
        assert!(
            d.next_thread() == id_of(higher),
            "the higher arrival takes the standby slot"
        );
        assert!(
            main.preempted,
            "the running thread is marked for the head requeue"
        );

        // The equal arrival: no request, a plain tail queueing.
        let mut d = dispatcher();
        let p = process(8);
        let main = thread(p);
        run(d, main);
        let equal = thread(p);
        d.make_ready(equal);
        assert!(d.next_thread().is_none(), "an equal arrival never requests");
        assert!(!main.preempted);
        assert_eq!(equal.state, ThreadState::Ready);
    }

    /// B4: an idle processor takes a readied thread as a handoff, not a preemption — nothing is
    /// displaced and nothing is flagged.
    #[test]
    fn an_idle_processor_takes_the_thread_without_preemption() {
        let mut d = dispatcher();
        let p = process(0);
        let idle = thread(p);
        d.install_idle_thread(idle.id());
        run(d, idle);

        let p2 = process(8);
        let t = thread(p2);
        d.make_ready(t);
        assert!(d.next_thread() == id_of(t));
        assert!(!idle.preempted, "the handoff displaces nobody");
    }
}
