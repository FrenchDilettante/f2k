//! Priority changes (KeSetPriorityThread, KeSetBasePriorityThread, KeSetPriorityProcess): the
//! state machine a change drives, and the base priority kept inside its class.

use super::{Dispatcher, ReadyQueue};
use crate::sched::list::{self, Cursor};
use crate::sched::process::{ProcessRef, ProcessThreads, SchedProcess};
use crate::sched::thread::{ThreadId, ThreadState};
use crate::sched::{HIGHEST_PRIORITY, REALTIME_BASE};

impl Dispatcher {
    /// Apply `priority` to `thread` and let its state decide what moves: a Ready thread requeues
    /// (lowered) or re-readies (raised); a Standby or Running thread being lowered looks for a
    /// replacement at or above the new priority; every other state takes the field change alone.
    /// Equal priority is a complete no-op.
    ///
    /// This is the raw state machine: it does not touch the quantum or the decay fields.
    /// [`Dispatcher::set_priority`] is the full form callers outside the scheduler use.
    pub fn apply_priority(&mut self, thread: impl Into<ThreadId>, priority: i8) {
        let thread = thread.into();
        let record = self.thread_mut(thread);
        let old = record.priority;
        if priority == old {
            return;
        }
        record.priority = priority;
        let (parked_on_process, state) = (record.parked_on_process, record.state);

        match state {
            ThreadState::Ready => {
                if parked_on_process {
                    // The parked shape never has a ready-queue membership to move.
                    return;
                }
                self.dequeue(thread, old);
                if priority < old {
                    list::push_back(self, ReadyQueue(priority as u8), thread);
                    self.ready_summary |= 1 << priority as u32;
                } else {
                    self.make_ready(thread);
                }
            }
            ThreadState::Standby => {
                if priority < old {
                    if let Some(replacement) = self.find_ready(priority) {
                        self.thread_mut(replacement).state = ThreadState::Standby;
                        self.set_next(Some(replacement));
                        self.make_ready(thread);
                    }
                }
            }
            ThreadState::Running if self.next_thread().is_none() && priority < old => {
                if let Some(replacement) = self.find_ready(priority) {
                    self.thread_mut(replacement).state = ThreadState::Standby;
                    self.set_next(Some(replacement));
                }
            }
            _ => {}
        }
    }

    /// Set `thread`'s priority the full form: replenish its quantum, clear the decay fields, then
    /// run the state machine. Returns the previous priority.
    pub fn set_priority(&mut self, thread: impl Into<ThreadId>, priority: i8) -> i8 {
        let thread = thread.into();
        let record = self.thread_mut(thread);
        let old = record.priority;
        let thread_quantum = record.thread_quantum();
        record.set_quantum(thread_quantum);
        record.decrement_count = 0;
        record.priority_decrement = 0;
        self.apply_priority(thread, priority);
        old
    }

    /// The increment of `thread`'s base priority over its process's: what a base-priority change
    /// would report as the previous value. A saturated thread reports its pin, not the raw delta.
    pub fn base_increment(&self, thread: impl Into<ThreadId>) -> i32 {
        let record = self.thread(thread.into());
        if record.saturation != 0 {
            return saturation_pin() * record.saturation as i32;
        }
        record.base_priority as i32 - record.process().base_priority as i32
    }

    /// Set `thread`'s base priority to its process's base plus `increment`, clamped inside the
    /// thread's priority class, and returns the previous increment (see [`base_increment`]). An
    /// increment at or beyond half the priority range in either direction pins (saturates) the
    /// thread to its class edge; later process base changes cannot move a saturated thread within
    /// the same class.
    pub fn set_base_priority(&mut self, thread: impl Into<ThreadId>, increment: i32) -> i32 {
        let thread = thread.into();
        let old_increment = self.base_increment(thread);

        let record = self.thread_mut(thread);
        record.saturation = 0;
        if increment.abs() >= saturation_pin() {
            record.saturation = if increment > 0 { 1 } else { -1 };
        }

        let process_base = record.process().base_priority as i32;
        let old_base = record.base_priority as i32;

        let mut new_base = process_base + increment;
        let new_priority;
        if process_base >= REALTIME_BASE as i32 {
            // Realtime process: the base stays in the realtime band and the priority follows it
            // exactly.
            new_base = new_base.clamp(REALTIME_BASE as i32, HIGHEST_PRIORITY as i32);
            new_priority = new_base;
        } else {
            // Variable process: the base stays in the variable band.
            if new_base >= REALTIME_BASE as i32 {
                new_base = REALTIME_BASE as i32 - 1;
            } else if new_base <= 0 {
                new_base = 1;
            }
            if record.saturation != 0 {
                new_priority = new_base;
            } else {
                let mut candidate = record.priority as i32 + (new_base - old_base)
                    - record.priority_decrement as i32;
                if candidate >= REALTIME_BASE as i32 {
                    candidate = REALTIME_BASE as i32 - 1;
                }
                new_priority = candidate;
            }
        }

        record.base_priority = new_base as i8;
        record.decrement_count = 0;
        record.priority_decrement = 0;
        if new_priority != record.priority as i32 {
            let thread_quantum = record.thread_quantum();
            record.set_quantum(thread_quantum);
            self.apply_priority(thread, new_priority as i8);
        }
        old_increment
    }

    /// Set the process's base priority to `new_base`, adjusting every attached thread's base and
    /// current priority within its class: a variable process keeps its threads in 1..15, a realtime
    /// one in 16..31. Saturated threads move only when the change crosses the class boundary — then
    /// they pin to their new class's edges; within a class they are left entirely alone. Returns
    /// the process's previous base priority.
    pub fn set_process_priority(&mut self, process: *mut SchedProcess, new_base: i8) -> i8 {
        let process = ProcessRef::of(process);
        // SAFETY: a process record outlives its threads' membership in its list (the attach's
        // contract), and this exclusive borrow of the dispatcher serializes every use of it; the
        // reference ends before the walk below.
        let old_base =
            core::mem::replace(unsafe { &mut process.get_mut().base_priority }, new_base);
        let adjustment = new_base as i32 - old_base as i32;

        // The walk reads each next thread before the priority machinery runs on the current one
        // (which never unlinks a thread from its process).
        let mut cursor = Cursor::front(self, ProcessThreads(process));
        while let Some(thread) = cursor.next(self) {
            let record = self.thread(thread);
            let mut new_priority = record.base_priority as i32 + adjustment;
            let saturation = record.saturation;
            if new_base >= REALTIME_BASE {
                new_priority = new_priority.clamp(REALTIME_BASE as i32, HIGHEST_PRIORITY as i32);
                if saturation == 0 || old_base < REALTIME_BASE {
                    if saturation > 0 {
                        new_priority = HIGHEST_PRIORITY as i32;
                    } else if saturation < 0 {
                        new_priority = REALTIME_BASE as i32;
                    }
                    self.apply_thread_adjustment(thread, new_priority);
                }
            } else {
                if new_priority >= REALTIME_BASE as i32 {
                    new_priority = REALTIME_BASE as i32 - 1;
                } else if new_priority <= 0 {
                    new_priority = 1;
                }
                if saturation == 0 || old_base >= REALTIME_BASE {
                    if saturation > 0 {
                        new_priority = REALTIME_BASE as i32 - 1;
                    } else if saturation < 0 {
                        new_priority = 1;
                    }
                    self.apply_thread_adjustment(thread, new_priority);
                }
            }
        }
        old_base
    }

    /// Apply one thread's adjusted base priority: store the base, replenish the quantum, clear the
    /// decay, and run the state machine.
    fn apply_thread_adjustment(&mut self, thread: ThreadId, new_priority: i32) {
        let record = self.thread_mut(thread);
        record.base_priority = new_priority as i8;
        let thread_quantum = record.thread_quantum();
        record.set_quantum(thread_quantum);
        record.decrement_count = 0;
        record.priority_decrement = 0;
        self.apply_priority(thread, new_priority as i8);
    }
}

/// Half the priority range: the saturation threshold and the value a saturated base reports as its
/// increment.
fn saturation_pin() -> i32 {
    (HIGHEST_PRIORITY as i32 + 1) / 2
}

#[cfg(test)]
mod tests {
    use crate::sched::dispatcher::rig::{charge_tick, id_of, quantum_end_requested, run, standby};
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;
    use crate::sched::{QUANTUM_RESET, QUANTUM_TICK};

    // --- The priority-change state machine --------------------------------

    /// An equal-priority set is a complete no-op.
    #[test]
    fn equal_priority_is_a_no_op() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        d.make_ready(t);
        let summary = d.ready_summary;

        d.apply_priority(t, 8);
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(d.ready_summary, summary);
        assert_eq!(d.find_ready(0), id_of(t));
    }

    /// A Ready thread being lowered moves to the tail of the new queue; the old queue's bit clears.
    #[test]
    fn a_ready_thread_lowered_moves_queues() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 12;
        d.make_ready(t);

        d.apply_priority(t, 8);
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(d.ready_summary, 1 << 8);
        assert_eq!(d.audit(), Ok(()));
        assert_eq!(d.find_ready(0), id_of(t));
    }

    /// A Ready thread being raised is re-readied: it re-enters the ready path (here, with nothing
    /// to preempt, at the tail of the new queue).
    #[test]
    fn a_ready_thread_raised_is_rereadied() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 8;
        d.make_ready(t);

        d.apply_priority(t, 10);
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(d.ready_summary, 1 << 10);
        assert_eq!(d.find_ready(10), id_of(t));
    }

    /// A thread parked on its process (the swap machinery's parking spot, never true here) takes
    /// the field change alone.
    #[test]
    fn a_parked_thread_takes_the_field_only() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 8;
        t.state = ThreadState::Ready;
        t.parked_on_process = true;

        d.apply_priority(t, 5);
        assert_eq!(t.priority(), 5);
        assert_eq!(d.ready_summary, 0);
        assert_eq!(d.audit(), Ok(()));
    }

    /// A Standby thread being lowered with a replacement available swaps: the replacement becomes
    /// standby, the thread re-readies.
    #[test]
    fn a_standby_thread_lowered_swaps_out() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 12;
        standby(d, t);
        let mut replacement = thread(p);
        replacement.priority = 10;
        d.make_ready(replacement);

        d.apply_priority(t, 8);
        assert_eq!(replacement.state(), ThreadState::Standby);
        assert_eq!(d.next_thread(), id_of(replacement));
        assert_eq!(t.state(), ThreadState::Ready);
        assert_eq!(d.ready_summary, 1 << 8);
        assert_eq!(d.find_ready(8), id_of(t));
    }

    /// A Standby thread being lowered with no replacement stays standby — a standby thread is on no
    /// ready list.
    #[test]
    fn a_standby_thread_lowered_without_replacement_stays() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 12;
        standby(d, t);

        d.apply_priority(t, 8);
        assert_eq!(t.priority(), 8);
        assert_eq!(t.state(), ThreadState::Standby);
        assert_eq!(d.next_thread(), id_of(t));
        assert_eq!(d.ready_summary, 0);
    }

    /// A Running thread being lowered with a candidate installs the candidate as standby; the
    /// running thread keeps Running.
    #[test]
    fn a_running_thread_lowered_installs_a_candidate() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 12;
        run(d, t);
        let mut candidate = thread(p);
        candidate.priority = 10;
        d.make_ready(candidate);

        d.apply_priority(t, 8);
        assert_eq!(candidate.state(), ThreadState::Standby);
        assert_eq!(d.next_thread(), id_of(candidate));
        assert_eq!(t.state(), ThreadState::Running);
        assert_eq!(t.priority(), 8);
    }

    /// A Running thread being lowered while a standby is pending takes the field change alone — the
    /// pending thread owns the slot.
    #[test]
    fn a_running_thread_lowered_with_standby_pending_is_untouched() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 12;
        run(d, t);
        let mut pending = thread(p);
        pending.priority = 14;
        standby(d, pending);
        let mut queued = thread(p);
        queued.priority = 10;
        d.make_ready(queued);

        d.apply_priority(t, 8);
        assert_eq!(d.next_thread(), id_of(pending));
        assert_eq!(queued.state(), ThreadState::Ready);
        assert_eq!(d.ready_summary, 1 << 10);
    }

    /// A Running thread being raised (or held) takes no dispatch action.
    #[test]
    fn a_running_thread_raised_takes_no_action() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 8;
        run(d, t);

        d.apply_priority(t, 12);
        assert_eq!(t.priority(), 12);
        assert!(d.next_thread().is_none());
        assert_eq!(d.ready_summary, 0);
    }

    /// Initialized, Terminated, Waiting and Transition take the field change alone.
    #[test]
    fn unscheduled_states_take_the_field_only() {
        let mut d = dispatcher();
        let p = process(8);
        for state in [
            ThreadState::Initialized,
            ThreadState::Terminated,
            ThreadState::Waiting,
            ThreadState::Transition,
        ] {
            let mut t = thread(p);
            t.state = state;
            d.apply_priority(t, 10);
            assert_eq!(t.priority(), 10, "{:?}: field only", state);
            assert_eq!(t.state(), state, "{:?}: state untouched", state);
        }
        assert_eq!(d.ready_summary, 0);
        assert_eq!(d.audit(), Ok(()));
    }

    /// The full set-priority form: replenish the quantum, clear the decay fields, then run the
    /// machine; the old priority returns.
    #[test]
    fn set_priority_replenishes_before_the_machine() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 8;
        t.set_quantum(0);
        t.decrement_count = 3;
        t.priority_decrement = 2;

        assert_eq!(d.set_priority(t, 10), 8);
        assert_eq!(t.priority(), 10);
        assert_eq!(t.quantum(), 6);
        assert_eq!(t.decrement_count(), 0);
        assert_eq!(t.priority_decrement(), 0);
    }

    /// B3: the priority-change arms produce the same request data as an arrival — a Ready thread
    /// raised above the running thread, and a Running thread lowered below a ready one.
    #[test]
    fn priority_changes_request_the_processor() {
        // A Ready thread raised: it re-readies through the strictly-higher rule.
        let mut d = dispatcher();
        let p = process(8);
        let main = thread(p);
        run(d, main);
        let raised = thread(p);
        d.make_ready(raised);
        d.apply_priority(raised, 9);
        assert!(d.next_thread() == id_of(raised));
        assert!(main.preempted);

        // A Running thread lowered: the replacement look selects a ready thread at or above the new
        // priority.
        let mut d = dispatcher();
        let p = process(9);
        let main = thread(p);
        run(d, main);
        let better = thread(p);
        d.make_ready(better); // equal to the runner: queued, no request
        assert!(d.next_thread().is_none());
        d.apply_priority(main, 7);
        assert!(
            d.next_thread() == id_of(better),
            "the lowered thread's replacement is selected"
        );
    }

    /// Base-priority saturation: an increment at or beyond half the range pins the thread; the
    /// query reports the pin.
    #[test]
    fn base_priority_saturation_pins_and_reports() {
        let mut d = dispatcher();
        let p = process(8);

        let mut high = thread(p);
        high.base_priority = 8;
        high.priority = 8;
        assert_eq!(d.set_base_priority(high, 17), 0);
        assert_eq!(high.saturation(), 1);
        assert_eq!(d.base_increment(high), 16);

        let mut low = thread(p);
        low.base_priority = 8;
        low.priority = 8;
        assert_eq!(d.set_base_priority(low, -16), 0);
        assert_eq!(low.saturation(), -1);
        assert_eq!(d.base_increment(low), -16);

        let mut free = thread(p);
        free.base_priority = 8;
        free.priority = 8;
        assert_eq!(d.set_base_priority(free, 5), 0);
        assert_eq!(free.saturation(), 0);
        assert_eq!(d.base_increment(free), 5);
    }

    /// Base-priority change in a variable process: the base clamps below the realtime band and the
    /// priority follows with the decay debt subtracted.
    #[test]
    fn base_priority_variable_class_clamps() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.base_priority = 8;
        t.priority = 10;
        t.priority_decrement = 2;

        d.set_base_priority(t, 9);
        assert_eq!(t.base_priority(), 15, "8 + 9 clamped below realtime");
        assert_eq!(t.priority(), 15, "10 + (15 - 8) - 2");
        assert_eq!(t.quantum(), 6, "a changed priority replenishes");
        assert_eq!(t.decrement_count(), 0);
        assert_eq!(t.priority_decrement(), 0);
    }

    /// Base-priority change in a realtime process: the base pins to the band and the priority
    /// equals the base.
    #[test]
    fn base_priority_realtime_class_pins() {
        let mut d = dispatcher();
        let p = process(24);
        let mut t = thread(p);
        t.base_priority = 24;
        t.priority = 26;

        d.set_base_priority(t, -30);
        assert_eq!(t.base_priority(), 16, "24 - 30 clamped up to the band");
        assert_eq!(t.priority(), 16, "realtime priority follows the base");

        d.set_base_priority(t, 30);
        assert_eq!(t.base_priority(), 31, "24 + 30 clamped down to the top");
        assert_eq!(t.priority(), 31);
    }

    /// The decay fields clear even when the computed priority does not change (and then the quantum
    /// is not replenished).
    #[test]
    fn base_priority_clears_decay_even_without_a_change() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.base_priority = 8;
        t.priority = 8;
        t.set_quantum(1);
        t.decrement_count = 5;
        t.priority_decrement = 0;

        d.set_base_priority(t, 0);
        assert_eq!(t.base_priority(), 8);
        assert_eq!(t.priority(), 8);
        assert_eq!(t.quantum(), 1, "no replenish without a change");
        assert_eq!(t.decrement_count(), 0);
        assert_eq!(t.priority_decrement(), 0);
    }

    // --- The process side -------------------------------------------------

    /// Process base-priority change within the variable class: every thread's base and priority
    /// move by the adjustment, clamped in the band; the quantum source stays the process's fixed
    /// value.
    #[test]
    fn process_priority_moves_variable_threads() {
        let mut d = dispatcher();
        let p = process(8);
        let mut a = thread(p);
        a.priority = 8;
        let mut b = thread(p);
        b.base_priority = 12;
        b.priority = 14;

        assert_eq!(d.set_process_priority(unsafe { &mut *p }, 12), 8);
        assert_eq!(unsafe { (*p).base_priority() }, 12);
        assert_eq!(a.base_priority(), 12);
        assert_eq!(a.priority(), 12);
        assert_eq!(b.base_priority(), 15, "12 + 4 clamped below realtime");
        assert_eq!(b.priority(), 15);
        assert_eq!(b.quantum(), 6, "the quantum source is the process");
        assert_eq!(unsafe { (*p).thread_quantum() }, 6);
        assert_eq!(d.audit(), Ok(()));
    }

    /// A process base-priority change into the realtime class clamps its threads into the realtime
    /// band.
    #[test]
    fn process_priority_into_realtime_clamps_threads() {
        let mut d = dispatcher();
        let p = process(8);
        let mut a = thread(p);
        a.priority = 8;

        d.set_process_priority(unsafe { &mut *p }, 16);
        assert_eq!(a.base_priority(), 16);
        assert_eq!(a.priority(), 16);
    }

    /// Crossing into the realtime class moves saturated threads to the realtime pins: high
    /// saturation to the top, low saturation to the band floor.
    #[test]
    fn process_priority_crossing_pins_saturated_threads() {
        let mut d = dispatcher();
        let p = process(8);
        let mut high = thread(p);
        high.saturation = 1;
        let mut low = thread(p);
        low.saturation = -1;

        d.set_process_priority(unsafe { &mut *p }, 16);
        assert_eq!(high.base_priority(), 31);
        assert_eq!(high.priority(), 31);
        assert_eq!(low.base_priority(), 16);
        assert_eq!(low.priority(), 16);
    }

    /// Saturated threads are untouched when the class does not cross — in either direction.
    #[test]
    fn process_priority_leaves_saturated_threads_within_a_class() {
        let mut d = dispatcher();

        // Realtime staying realtime: a saturated thread keeps its pinned base, priority and
        // quantum.
        let p = process(20);
        let mut t = thread(p);
        t.base_priority = 31;
        t.priority = 31;
        t.saturation = 1;
        t.set_quantum(2);
        d.set_process_priority(unsafe { &mut *p }, 24);
        assert_eq!(t.base_priority(), 31, "untouched by the walk");
        assert_eq!(t.priority(), 31);
        assert_eq!(t.quantum(), 2);

        // Variable staying variable.
        let p = process(8);
        let mut t = thread(p);
        t.base_priority = 15;
        t.priority = 15;
        t.saturation = 1;
        t.set_quantum(2);
        d.set_process_priority(unsafe { &mut *p }, 10);
        assert_eq!(t.base_priority(), 15);
        assert_eq!(t.priority(), 15);
        assert_eq!(t.quantum(), 2);
    }

    /// Crossing from realtime down to variable pins saturated threads to the variable edges.
    #[test]
    fn process_priority_crossing_down_pins_saturated_threads() {
        let mut d = dispatcher();
        let p = process(20);
        let mut high = thread(p);
        high.saturation = 1;
        let mut low = thread(p);
        low.saturation = -1;

        d.set_process_priority(unsafe { &mut *p }, 10);
        assert_eq!(high.base_priority(), 15, "the variable ceiling");
        assert_eq!(high.priority(), 15);
        assert_eq!(low.base_priority(), 1, "the variable floor");
        assert_eq!(low.priority(), 1);
    }

    /// A1b: the foreground switch (PsSetProcessPriorityByClass): the process's thread quantum
    /// stretched, then its base set again, hands every thread of it — the running one too — a
    /// fresh quantum of the new length and clears its boost; a stretched quantum survives five
    /// ticks and ends on the sixth, and the reset keeps the stretch until the process goes back.
    #[test]
    fn the_foreground_switch_stretches_every_threads_quantum() {
        let mut d = dispatcher();
        let p = process(8);
        let (t, mut u) = (thread(p), thread(p));
        run(d, t);
        u.priority = 10;
        charge_tick();
        assert_eq!(t.quantum(), QUANTUM_RESET - QUANTUM_TICK);

        let stretched = 3 * QUANTUM_RESET;
        unsafe { (*p).set_thread_quantum(stretched) };
        d.set_process_priority(unsafe { &mut *p }, 8);
        assert_eq!(t.quantum(), stretched, "the running thread's fresh quantum");
        assert_eq!(u.quantum(), stretched);
        assert_eq!(u.priority(), 8, "the boost cleared");

        for _ in 0..5 {
            charge_tick();
            assert!(!quantum_end_requested());
        }
        charge_tick();
        assert!(quantum_end_requested(), "the sixth tick ends it");
        assert!(d.dispatch_target().is_none());
        assert_eq!(t.quantum(), stretched, "the reset keeps the stretch");

        // Back to the background: the base quantum again.
        unsafe { (*p).set_thread_quantum(QUANTUM_RESET) };
        d.set_process_priority(unsafe { &mut *p }, 8);
        assert_eq!(t.quantum(), QUANTUM_RESET);
        charge_tick();
        charge_tick();
        assert!(quantum_end_requested());
    }
}
