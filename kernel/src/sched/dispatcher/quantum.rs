//! The quantum: the tick's charge, the quantum end's decay and round-robin (KiQuantumEnd), the
//! completed wait's charge, and the yield (NtYieldExecution).

use super::{tick_count, Dispatcher, ReadyQueue};
use crate::sched::list;
use crate::sched::processor::charged_tick;
use crate::sched::thread::{ThreadId, ThreadState};
use crate::sched::{QUANTUM_WAIT_CHARGE, REALTIME_BASE, TIME_CRITICAL_CEILING};

impl Dispatcher {
    /// The yield SwitchToThread asks for (the platform's NtYieldExecution): when any ready thread
    /// at priority 1 or above can take the processor — a lower-priority one included — the running
    /// `thread` gives it up: its quantum replenished, its priority decayed one step toward its base
    /// (the decay debt consumed), and it queues at the tail of its level directly. It does not go
    /// through [`Dispatcher::make_ready`], which would let it take the standby slot straight back
    /// from a lower-priority thread. Returns whether it yielded; the caller then switches away.
    pub fn yield_execution(&mut self, thread: impl Into<ThreadId>) -> bool {
        let thread = thread.into();
        if self.next_thread().is_none() {
            self.standby_from_ready(1);
        }
        if self.next_thread().is_none() {
            return false;
        }
        let tick = tick_count();
        let record = self.thread_mut(thread);
        let thread_quantum = record.thread_quantum();
        record.set_quantum(thread_quantum);
        if record.priority < REALTIME_BASE {
            let decayed = record.priority - (record.priority_decrement + 1);
            record.priority = decayed.max(record.base_priority);
            record.priority_decrement = 0;
        }
        record.preempted = false;
        record.state = ThreadState::Ready;
        record.wait_time = tick;
        let priority = record.priority;
        list::push_back(self, ReadyQueue(priority as u8), thread);
        self.ready_summary |= 1 << priority as u32;
        true
    }

    /// The end of the running thread's quantum: reset the quantum, decay the priority one step
    /// toward the base (consuming any outstanding decay debt), and decide who runs next. A realtime
    /// thread does not decay; if its priority is unchanged and no standby is pending, the
    /// equal-priority ready thread takes the standby slot — round-robin among equals. A realtime
    /// thread whose process exempts it never ends its quantum at all (its quantum is refilled to
    /// the maximum instead). Returns the standby thread if one was selected.
    pub fn quantum_end(&mut self) -> Option<ThreadId> {
        let thread = self
            .current()
            .expect("quantum end without a running thread");
        let record = self.thread_mut(thread);
        if record.quantum() > 0 {
            return self.next_thread();
        }

        let process = record.process();
        let (disable_quantum, thread_quantum) = (process.disable_quantum, process.thread_quantum);
        if disable_quantum && record.priority >= REALTIME_BASE {
            record.set_quantum(i8::MAX);
            return self.next_thread();
        }

        record.set_quantum(thread_quantum);
        let priority = record.priority;
        let mut new_priority = priority;
        if priority < REALTIME_BASE {
            new_priority = (priority - record.priority_decrement - 1).max(record.base_priority);
            record.priority_decrement = 0;
        }

        if new_priority != priority {
            self.apply_priority(thread, new_priority);
        } else if self.next_thread().is_none() {
            self.standby_from_ready(priority);
        }
        // A thread whose quantum ended goes behind its equals when it is displaced, whatever
        // displaced it: an earlier arrival's preemption mark must not put it back at the head.
        if self.next_thread().is_some() {
            self.thread_mut(thread).preempted = false;
        }
        self.next_thread()
    }

    /// Charge one clock tick against `thread`'s quantum, as the clock charges the running thread's
    /// ([`crate::sched::processor::ThreadSlots::charge_running_tick`]). Returns whether the quantum
    /// ended: the charge leaves a positive quantum alone; at zero it flags the end — except for the
    /// idle thread, which is never flagged (so its quantum runs off the bottom, and nothing reads
    /// it).
    pub fn tick_quantum(&mut self, thread: impl Into<ThreadId>) -> bool {
        let thread = thread.into();
        let record = self.thread_mut(thread);
        let quantum = charged_tick(record.quantum());
        record.set_quantum(quantum);
        if quantum > 0 {
            return false;
        }
        Some(thread) != self.idle_thread()
    }

    /// Charge one completed wait against `thread`'s quantum, with the same decay at exhaustion as a
    /// quantum end. Realtime threads and threads with a time-critical base replenish outright. The
    /// wait machinery calls this at wait exit; the arithmetic lives here because the quantum ledger
    /// is one discipline. Returns whether the charge exhausted the quantum with the priority left
    /// where it was — the condition the no-wait tail's round-robin acts on.
    pub fn charge_wait(&mut self, thread: impl Into<ThreadId>) -> bool {
        let record = self.thread_mut(thread.into());
        let thread_quantum = record.thread_quantum();
        if record.priority >= REALTIME_BASE || record.base_priority >= TIME_CRITICAL_CEILING {
            record.set_quantum(thread_quantum);
            return false;
        }
        let quantum = record.quantum() - QUANTUM_WAIT_CHARGE;
        if quantum > 0 {
            record.set_quantum(quantum);
            return false;
        }
        record.set_quantum(thread_quantum);
        let priority = record.priority;
        record.priority =
            (record.priority - (record.priority_decrement + 1)).max(record.base_priority);
        record.priority_decrement = 0;
        record.priority == priority
    }
}

#[cfg(test)]
mod tests {
    use crate::sched::dispatcher::rig::{charge_tick, id_of, quantum_end_requested, run};
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;
    use crate::sched::{QUANTUM_RESET, QUANTUM_TICK};

    // --- Quantum reset and end decay --------------------------------------

    /// The tick cadence: 3 charged per tick, one quantum spans two ticks, and the end is flagged at
    /// zero — except for the idle thread.
    #[test]
    fn the_tick_charges_three_and_flags_at_zero() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.set_quantum(6);

        assert!(!d.tick_quantum(t));
        assert_eq!(t.quantum(), 3);
        assert!(d.tick_quantum(t));
        assert_eq!(t.quantum(), 0);

        // The idle thread is never flagged.
        d.install_idle_thread(t.id());
        assert!(!d.tick_quantum(t));
        assert_eq!(t.quantum(), -3);
    }

    /// Quantum end resets the quantum to the process value first.
    #[test]
    fn quantum_end_resets_the_quantum() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        t.set_quantum(0);

        assert!(d.quantum_end().is_none());
        assert_eq!(t.quantum(), 6);
    }

    /// Variable-class decay: one priority step per quantum.
    #[test]
    fn quantum_end_decays_one_step() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 10;
        run(d, t);
        t.set_quantum(0);

        d.quantum_end();
        assert_eq!(t.priority(), 9);
        assert_eq!(t.quantum(), 6);
        assert_eq!(t.priority_decrement(), 0);
    }

    /// The decay floors at the base priority, and at the floor the equal-priority round-robin takes
    /// over.
    #[test]
    fn quantum_end_decays_to_the_floor() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 8;
        run(d, t);
        t.set_quantum(0);

        assert!(d.quantum_end().is_none());
        assert_eq!(t.priority(), 8);
        assert_eq!(t.quantum(), 6);
    }

    /// The decay consumes the outstanding debt, then clears it.
    #[test]
    fn quantum_end_consumes_the_decay_debt() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        t.priority = 10;
        t.priority_decrement = 3;
        run(d, t);
        t.set_quantum(0);

        d.quantum_end();
        assert_eq!(t.priority(), 8, "10 - 3 - 1 = 6, floored at the base");
        assert_eq!(t.priority_decrement(), 0);
    }

    /// Realtime threads do not decay: at quantum end an equal ready thread takes the standby slot —
    /// round-robin among equals.
    #[test]
    fn quantum_end_round_robins_realtime_equals() {
        let mut d = dispatcher();
        let p = process(24);
        let mut t = thread(p);
        t.priority = 24;
        run(d, t);
        t.set_quantum(0);
        let mut equal = thread(p);
        equal.priority = 24;
        d.make_ready(equal);

        let selected = d.quantum_end();
        assert_eq!(selected, id_of(equal));
        assert_eq!(equal.state(), ThreadState::Standby);
        assert_eq!(d.next_thread(), id_of(equal));
        assert_eq!(t.priority(), 24, "no decay in the realtime band");
        assert_eq!(t.quantum(), 6);
    }

    /// A realtime thread whose process exempts it never ends its quantum: the quantum refills to
    /// the maximum instead.
    #[test]
    fn quantum_end_exempt_realtime_never_ends() {
        let mut d = dispatcher();
        let p = process(24);
        unsafe { (*p).set_disable_quantum(true) };
        let mut t = thread(p);
        t.priority = 24;
        run(d, t);
        t.set_quantum(0);

        assert!(d.quantum_end().is_none());
        assert_eq!(t.quantum(), i8::MAX);
        assert_eq!(t.priority(), 24);
        assert!(d.next_thread().is_none());
    }

    /// The yield: nothing ready, no yield; a ready lower-priority thread takes the processor, and
    /// the yielder queues behind it at its decayed priority.
    #[test]
    fn the_yield_hands_the_processor_to_any_ready_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let mut running = thread(p);
        running.priority = 10;
        running.base_priority = 8;
        run(d, running);
        assert!(!d.yield_execution(running), "nothing else is ready");
        assert_eq!(running.priority(), 10, "a refused yield changes nothing");

        let mut low = thread(p);
        low.priority = 4;
        low.base_priority = 4;
        d.make_ready(low);
        assert!(d.yield_execution(running));
        assert_eq!(
            d.next_thread(),
            id_of(low),
            "the lower-priority thread is selected"
        );
        assert_eq!(running.state(), ThreadState::Ready);
        assert_eq!(running.priority(), 9, "decayed one step");
        assert_eq!(d.find_ready(0), id_of(running));
    }

    /// The wait charge: one unit per completed wait, with the quantum-end decay at exhaustion;
    /// realtime threads and time-critical bases replenish outright.
    #[test]
    fn the_wait_charge_decays_at_exhaustion() {
        let mut d = dispatcher();
        let p = process(8);

        let mut t = thread(p);
        t.priority = 10;
        t.set_quantum(4);
        d.charge_wait(t);
        assert_eq!(t.quantum(), 3);

        // Exhaustion: reset and decay, floored at the base.
        let mut t = thread(p);
        t.priority = 10;
        t.priority_decrement = 2;
        t.set_quantum(1);
        d.charge_wait(t);
        assert_eq!(t.quantum(), 6);
        assert_eq!(t.priority(), 8, "10 - 2 - 1 = 7, floored at the base");
        assert_eq!(t.priority_decrement(), 0);

        // Realtime replenishes outright.
        let mut t = thread(p);
        t.priority = 24;
        t.set_quantum(5);
        d.charge_wait(t);
        assert_eq!(t.quantum(), 6);
        assert_eq!(t.priority(), 24);

        // A time-critical base replenishes outright.
        let mut t = thread(p);
        t.priority = 10;
        t.base_priority = 14;
        t.set_quantum(2);
        d.charge_wait(t);
        assert_eq!(t.quantum(), 6);
    }

    // --- The tick's quantum charge ----------------------------------------

    /// A1: the two-tick cadence — the charge is half the reset, so a fresh quantum survives exactly
    /// one full tick and ends on the second; the window's decision resets it, and the cycle
    /// repeats.
    #[test]
    fn the_quantum_charge_runs_out_every_second_tick() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);

        // One charge: mid-quantum, no request.
        charge_tick();
        assert_eq!(t.quantum(), QUANTUM_RESET - QUANTUM_TICK);
        assert!(
            !quantum_end_requested(),
            "a mid-quantum charge requests nothing"
        );

        // Second charge: the quantum ends, the request is armed.
        charge_tick();
        assert_eq!(t.quantum(), 0);
        assert!(quantum_end_requested(), "the quantum end arms the request");

        // The window consumes the request; with nobody else schedulable the decision resets the
        // quantum and the thread continues.
        assert!(d.dispatch_target().is_none());
        assert!(!quantum_end_requested(), "the window consumes the request");
        assert_eq!(t.quantum(), QUANTUM_RESET);

        // The cycle repeats.
        charge_tick();
        assert!(!quantum_end_requested());
        charge_tick();
        assert!(quantum_end_requested());
    }

    /// A2: the charge is mode- and context-blind — it lands on whoever is current, taking no frame
    /// and no mode, whatever the tick interrupted.
    #[test]
    fn the_charge_lands_on_whoever_is_current() {
        let d = dispatcher();
        let p = process(8);
        let a = thread(p);
        let b = thread(p);
        run(d, a);
        charge_tick();
        assert_eq!(a.quantum(), QUANTUM_RESET - QUANTUM_TICK);
        assert_eq!(
            b.quantum(),
            QUANTUM_RESET,
            "a non-current thread is untouched"
        );

        run(d, b);
        charge_tick();
        assert_eq!(b.quantum(), QUANTUM_RESET - QUANTUM_TICK);
        assert_eq!(a.quantum(), QUANTUM_RESET - QUANTUM_TICK);
    }

    /// A3: the end test is signed — a charge landing on an already-exhausted quantum still ends it
    /// (zero or negative, not merely zero).
    #[test]
    fn an_exhausted_quantum_still_ends() {
        let d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        t.set_quantum(2);
        charge_tick();
        assert_eq!(t.quantum(), -1);
        assert!(quantum_end_requested());
    }

    /// A4: the idle thread is charged like any other thread but never requests — the gate sits
    /// between the charge and the request, never around the charge.
    #[test]
    fn the_idle_thread_is_charged_but_never_requests() {
        let mut d = dispatcher();
        let p = process(0);
        let mut idle = thread(p);
        d.install_idle_thread(idle.id());
        run(d, idle);

        charge_tick();
        assert_eq!(idle.quantum(), QUANTUM_RESET - QUANTUM_TICK);
        assert!(!quantum_end_requested());
        charge_tick();
        assert_eq!(idle.quantum(), 0, "the idle thread's quantum is real data");
        assert!(!quantum_end_requested(), "only the request is gated");
        assert!(d.dispatch_target().is_none());

        // The ledger's floor: a charge at the byte floor saturates (the counter is a signed byte)
        // rather than wrapping to a positive quantum — the never-reset ledger rests at the floor,
        // and no request ever arms.
        idle.set_quantum(i8::MIN);
        charge_tick();
        assert_eq!(idle.quantum(), i8::MIN);
        assert!(!quantum_end_requested());
    }

    /// A thread charged past its quantum without a dispatch window stays exhausted: the charge
    /// saturates at the byte floor instead of wrapping back to a positive quantum (about 43 ticks
    /// at the reset value) and silently granting the thread another one.
    #[test]
    fn an_overcharged_quantum_never_wraps_positive() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        t.set_quantum(i8::MIN + 1);
        assert!(d.tick_quantum(t));
        assert_eq!(t.quantum(), i8::MIN);
        assert!(d.tick_quantum(t), "still exhausted at the floor");
        assert_eq!(t.quantum(), i8::MIN);
    }
}
