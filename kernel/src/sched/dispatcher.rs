//! The dispatcher: the ready queues, the processor's thread slots, and the dispatcher database.
//!
//! Every method runs under the dispatcher lock (KiDispatcherLock, [`super::DISPATCHER`]'s cell
//! lock) at the dispatch level: the level excludes the rest of the holder's processor, the lock
//! every other processor. It owns the ready lists, one per priority level, summarized in a bitmap
//! whose bit P is set while list P is non-empty, the records they link ([`super::database`]), and
//! writes the processor's thread slots in its control region ([`super::processor`]): `current`
//! (Running), `next` (the Standby thread the next switch enters) and `idle` (the resting thread).
//! Selection is the bitmap: the highest set bit at or above the floor names the queue, FIFO.
//!
//! The state machines in the submodules decide, from a thread's state, what a change of priority,
//! a boost, or the end of a quantum does to the queues and the slots. They never switch: selecting
//! the next thread stops at Standby, and turning Standby into Running is the context switch's
//! business. The submodules: `ready` (the queues and selection), `priority`, `boost`, `quantum`,
//! `window` (the dispatch decision and its switch), `termination` and `process` (a thread's
//! process and address space).

mod boost;
mod priority;
mod process;
mod quantum;
mod ready;
mod termination;
mod window;

#[cfg(target_arch = "x86")]
pub use window::deliver_pending;
pub use window::dispatch_on_lower;

use super::database::Database;
use super::list::{IndexList, ListKind};
use super::processor::ThreadSlots;
use super::thread::{Thread, ThreadId};
use super::timer::TimerTable;
use super::wait::WaitingList;
use super::PRIORITY_LEVELS;

/// The priority increment a termination's exit APC grants the thread whose wait it breaks
/// (Windows 2000's PspTerminateThreadByPointer queues it with 2): the thread runs its exit soon.
pub const EXIT_APC_INCREMENT: i8 = 2;

/// How long a thread sits ready without running before the balance-set scan boosts it, in ticks:
/// the platform's constant (four of its nominal 75-tick seconds), about three seconds at this
/// clock's 10 ms tick.
pub const READY_WITHOUT_RUNNING: u64 = 4 * 75;
/// How many ready threads one balance-set scan examines at most.
pub const THREAD_SCAN_LIMIT: usize = 16;
/// How many ready threads one balance-set scan boosts at most.
pub const THREAD_READY_LIMIT: usize = 10;

/// The ready queue of one priority level.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ReadyQueue(pub u8);

impl ListKind for ReadyQueue {
    type Entry = ThreadId;
}

/// The dispatcher: ready queues, the summary, and the database. The processor slots it writes are
/// the processor control region's ([`ThreadSlots`]).
pub struct Dispatcher {
    /// One ready list per priority level.
    pub(super) ready: [IndexList<ReadyQueue>; PRIORITY_LEVELS],
    /// Bit P set while `ready[P]` is non-empty.
    ready_summary: u32,
    /// Whether the processor is running its idle thread (and a readied thread takes it
    /// immediately).
    processor_idle: bool,
    /// The waiting threads: the blocked-on-a-wait set, for the audit's walk.
    pub(super) waiting: IndexList<WaitingList>,
    /// The timer table: the due-time-ordered home of wait timeouts, driven by the clock's deferred
    /// expiry work.
    pub(super) timer_table: TimerTable,
    /// The priority level the next balance-set scan starts at (the scans take turns over the
    /// levels).
    scan_level: i8,
    /// The records: threads, the dispatcher objects' bodies, the APC records.
    pub(crate) db: Database,
}

// SAFETY: the dispatcher's raw pointers name pinned process records (a thread's owner and
// address-space process) and embedded waitable headers, each kept alive and in place by its owner
// while linked, and its own thread records' directory and chunks (nonpaged-pool pages it holds).
// The dispatcher is reached only through its dispatch-level cell, whose lock (KiDispatcherLock)
// grants it to one holder at a time, so the guard's holder alone reaches what they point at.
unsafe impl Send for Dispatcher {}

impl Dispatcher {
    /// Write an empty dispatcher at `dispatcher`: empty queues, empty processor slots, an empty
    /// timer table on the clock's interval, and a fresh database.
    ///
    /// # Safety
    ///
    /// `dispatcher` is valid for writes, aligned, and the records' final address; its previous
    /// contents are overwritten, not dropped.
    pub unsafe fn write_empty(dispatcher: *mut Dispatcher) {
        use crate::sync::field::field_ptr;
        let at = dispatcher;
        let timers = TimerTable::new(crate::interrupt::clock::INTERVAL_100NS as u64);
        // SAFETY: the caller's contract, for each field in turn; every field is written.
        unsafe { field_ptr!(at, Dispatcher, ready).write([IndexList::new(); PRIORITY_LEVELS]) };
        // SAFETY: as above.
        unsafe { field_ptr!(at, Dispatcher, ready_summary).write(0) };
        // SAFETY: as above.
        unsafe { field_ptr!(at, Dispatcher, processor_idle).write(false) };
        // SAFETY: as above.
        unsafe { field_ptr!(at, Dispatcher, waiting).write(IndexList::new()) };
        // SAFETY: as above.
        unsafe { field_ptr!(at, Dispatcher, timer_table).write(timers) };
        // SAFETY: as above.
        unsafe { field_ptr!(at, Dispatcher, scan_level).write(1) };
        // SAFETY: as above.
        unsafe { Database::write_empty(field_ptr!(at, Dispatcher, db)) };
        slots().reset();
        TimerTable::publish_empty();
    }

    /// The ready-summary and wait-structure invariants: bit P is set exactly while ready list P is
    /// non-empty, and the wait blocks and waiting threads agree.
    pub fn audit(&self) -> Result<(), &'static str> {
        let mut summary = 0u32;
        for (level, queue) in self.ready.iter().enumerate() {
            if !queue.is_empty() {
                summary |= 1 << level;
            }
        }
        if summary != self.ready_summary {
            return Err("ready summary does not match the ready queues");
        }
        self.audit_waits()
    }

    /// The Standby thread, if one is selected.
    pub fn next_thread(&self) -> Option<ThreadId> {
        slots().next()
    }

    /// Select `thread` into the standby slot, or empty it.
    fn set_next(&mut self, thread: Option<ThreadId>) {
        slots().set_next(thread);
    }

    /// The Running thread (see [`super::current_thread`]).
    pub fn current(&self) -> Option<ThreadId> {
        slots().current()
    }

    /// The idle thread, once installed.
    pub fn idle_thread(&self) -> Option<ThreadId> {
        slots().idle()
    }

    /// Whether the processor is running its idle thread.
    pub fn processor_idle(&self) -> bool {
        self.processor_idle
    }

    /// Whether a switch away from the idle thread is warranted: a Standby thread is pending or any
    /// ready queue is non-empty. The idle loop's next-thread check, as a query.
    pub fn has_schedulable(&self) -> bool {
        self.next_thread().is_some() || self.ready_summary != 0
    }

    /// Install the idle thread and mark the processor idle. The boot install: the processor is
    /// executing this very thread, so it also takes the current slot.
    pub fn install_idle_thread(&mut self, thread: ThreadId) {
        let slots = slots();
        slots.set_idle(Some(thread));
        self.processor_idle = true;
        slots.set_current(Some(thread));
        slots.set_next(None);
        self.thread(thread).switch_in();
    }

    /// The switch's install: the selected thread takes the current slot; the processor is idle
    /// exactly when it is the idle thread with nothing schedulable (a process's last thread hands
    /// over to the idle thread for its reap with threads still ready: they keep their places, and
    /// one readied meanwhile queues among them instead of taking an idle processor). The quantum
    /// and user-copy attribution move between the records and the slots masked: the clock charges
    /// the slot, and no tick may land between the halves. The swap writes Standby to Running.
    ///
    /// Returns the selected thread's record's address, what the swap is handed.
    pub fn enter(&mut self, selected: ThreadId) -> *mut Thread {
        let slots = slots();
        let _masked = crate::pcr::pcr().mask_guard();
        if let Some(running) = slots.current() {
            self.thread_mut(running).switch_out();
        }
        slots.set_current(Some(selected));
        let record = self.thread_mut(selected);
        record.switch_in();
        let record: *mut Thread = record;
        self.processor_idle = Some(selected) == slots.idle() && !self.has_schedulable();
        record
    }
}

/// The processor's thread slots, which the dispatcher writes.
fn slots() -> &'static ThreadSlots {
    &crate::pcr::pcr().threads
}

/// The clock's tick count (Windows 2000's KeTickCount, read unlocked): the stamp a thread takes as
/// it joins a ready queue, which the balance-set scan measures ready-without-running time against.
#[cfg(target_arch = "x86")]
fn tick_count() -> u64 {
    crate::interrupt::clock::ticks()
}

/// The host's tick count: what the tests set ([`set_test_ticks`]), per test thread.
#[cfg(not(target_arch = "x86"))]
fn tick_count() -> u64 {
    host_ticks::TICKS.with(core::cell::Cell::get)
}

#[cfg(not(target_arch = "x86"))]
mod host_ticks {
    extern crate std;

    std::thread_local! {
        /// The tick count the host's dispatcher reads.
        pub static TICKS: core::cell::Cell<u64> = const { core::cell::Cell::new(0) };
    }
}

/// Set the host's tick count, as the clock advances the kernel's.
#[cfg(test)]
pub(crate) fn set_test_ticks(ticks: u64) {
    host_ticks::TICKS.with(|cell| cell.set(ticks));
}

/// The host tests' shared rig: threads and processes live at fixed addresses while linked, so it
/// leaks them.
#[cfg(test)]
mod rig {
    use super::slots;
    use crate::sched::testkit::Rec;
    use crate::sched::thread::{Thread, ThreadId, ThreadState};

    /// Run `t` as the processor's current thread.
    pub(super) fn run(d: crate::sched::testkit::Disp, mut t: Rec<Thread>) {
        install_current(d, t.id());
        t.state = ThreadState::Running;
    }

    /// Put `thread` in the processor's current slot, its quantum handed over as a switch hands it,
    /// and nothing else changed.
    pub(super) fn install_current(mut d: crate::sched::testkit::Disp, thread: ThreadId) {
        if let Some(running) = d.current() {
            d.thread_mut(running).switch_out();
        }
        slots().set_current(Some(thread));
        d.thread(thread).switch_in();
    }

    /// Make `t` the processor's standby thread.
    pub(super) fn standby(mut d: crate::sched::testkit::Disp, mut t: Rec<Thread>) {
        d.set_next(Some(t.id()));
        t.state = ThreadState::Standby;
    }

    /// One full tick's charge of the running thread's quantum, as the clock interrupt makes it.
    pub(super) fn charge_tick() {
        crate::level::raised::<crate::level::Clock, _>(|clock| {
            slots().charge_running_tick(clock, false)
        });
    }

    /// Whether a tick's charge requested the dispatch window's quantum decision.
    pub(super) fn quantum_end_requested() -> bool {
        slots().quantum_end_requested()
    }

    /// `t`'s id, as the selection entries and the processor slots hold it.
    pub(super) fn id_of(t: Rec<Thread>) -> Option<ThreadId> {
        Some(t.id())
    }
}

#[cfg(test)]
mod tests {
    use crate::sched::dispatcher::rig::{charge_tick, install_current, run};
    use crate::sched::dispatcher::slots;
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::{QUANTUM_RESET, QUANTUM_TICK};

    /// A fresh dispatcher: 32 empty ready lists, no summary bits, an empty processor, the invariant
    /// holds.
    #[test]
    fn dispatcher_starts_empty() {
        let d = dispatcher();
        for queue in d.ready.iter() {
            assert!(queue.is_empty());
        }
        assert_eq!(d.ready_summary, 0);
        assert!(!d.processor_idle);
        assert!(d.current().is_none());
        assert!(d.next_thread().is_none());
        assert!(d.idle_thread().is_none());
        assert_eq!(d.audit(), Ok(()));
    }

    /// A1a: a tick charges the running thread's kernel or user time as the interrupted mode says,
    /// in the slots while it runs; the switch hands the times back to its record, and the
    /// incoming thread's come out of its own.
    #[test]
    fn the_run_times_follow_the_switch() {
        let d = dispatcher();
        let p = process(8);
        let (a, b) = (thread(p), thread(p));
        run(d, a);
        let charge = |user_mode| {
            crate::level::raised::<crate::level::Clock, _>(|clock| {
                slots().charge_running_tick(clock, user_mode)
            })
        };
        charge(true);
        charge(true);
        charge(false);
        assert_eq!(a.run_ticks(), (1, 2), "in the slots while it runs");
        install_current(d, b.id());
        charge(false);
        assert_eq!(a.run_ticks(), (1, 2), "in its record once switched out");
        assert_eq!(b.run_ticks(), (1, 0));
        install_current(d, a.id());
        charge(true);
        assert_eq!((a.run_ticks(), b.run_ticks()), ((1, 3), (1, 0)));
    }

    /// A1b: the running thread's quantum is the processor's while it runs — the clock charges it in
    /// the slots, without the dispatcher — and the switch hands it back to the record, the incoming
    /// thread's coming out of its own.
    #[test]
    fn the_running_quantum_lives_in_the_processor_slots() {
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        let b = thread(p);
        d.enter(a.id());
        assert_eq!(slots().quantum(), QUANTUM_RESET);

        charge_tick();
        assert_eq!(slots().quantum(), QUANTUM_RESET - QUANTUM_TICK);
        assert_eq!(
            a.quantum(),
            QUANTUM_RESET - QUANTUM_TICK,
            "read where it is kept"
        );

        d.enter(b.id());
        assert_eq!(
            a.quantum(),
            QUANTUM_RESET - QUANTUM_TICK,
            "handed back at the switch"
        );
        assert_eq!(
            slots().quantum(),
            QUANTUM_RESET,
            "the incoming thread's own"
        );
        d.enter(a.id());
        assert_eq!(slots().quantum(), QUANTUM_RESET - QUANTUM_TICK);
    }
}
