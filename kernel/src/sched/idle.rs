//! The idle thread: the processor's resting thread and its loop.
//!
//! Priority 0 (never queued — selection reaches it only as the fallback), the kernel's own process
//! as owner, the boot stack (mapped in every address space, hence no gate-window slot), no TEB. The
//! processor is already executing it at install, so it is entered directly, never through the
//! startup frame. Its record is the dispatcher database's last thread record, which no thread
//! object names.
//!
//! The loop: the deferred-work queue drains first, then an ended process is reaped, then the
//! next-thread check, then the idle call — interrupts disabled going into a decision pass, enabled
//! coming out, and the halt never reached with them disabled. The reap runs here because the idle
//! thread's stack and address space survive every process: a process's last thread switches to
//! it, and it tears the process down (and, on a suite boot, creates the next).

use super::dispatcher::Dispatcher;
use super::process::PinnedProcess;
use super::thread::{ThreadId, ThreadState};

/// Install `idle` as the processor's idle thread: attach it to the kernel's own process record, set
/// its stack to `stack_top`, mark it Running (the processor is executing it), and hand it to the
/// dispatcher. `process` is pinned for the kernel's life: the boot's static, or a test's leaked
/// record. Host-tested; the loop itself is target-only.
pub fn install(
    idle: ThreadId,
    process: &'static PinnedProcess,
    dispatcher: &mut Dispatcher,
    stack_top: u32,
) {
    process.attach(dispatcher, idle);

    let record = dispatcher.thread_mut(idle);
    // The boot stack: the idle thread runs under any address space, so its stack must be one that
    // is mapped in all of them.
    record.initial_stack = stack_top;
    record.kernel_stack = stack_top;
    // No user mode, no TEB: a switch to the idle thread rewrites the TEB descriptor's base to null
    // — harmless, nothing in ring 0 reads FS and the idle thread never enters ring 3.
    record.teb_va = 0;
    // The processor is executing this very thread: Running at install, straight past the
    // Initialized state attach leaves.
    record.state = ThreadState::Running;

    dispatcher.install_idle_thread(idle);
}

/// One decision of the idle loop, in the decided order: the drain first, then the reap, then the
/// next-thread check, then the idle call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IdleAction {
    /// Drain the deferred-work queue (a drain may ready a thread; the caller re-steps after it).
    DrainDpc,
    /// Tear down the process whose last thread has ended (a suite boot's next leg may be readied
    /// by it; the caller re-steps after it).
    Reap,
    /// A thread is schedulable: leave the loop toward the switch (the switch's own interrupt
    /// discipline takes over).
    SwitchToNext,
    /// The idle call: enable interrupts, then halt — the interrupt return is the wake.
    IdleCall,
}

/// The idle loop's decision order as a pure function: the drain precedes the reap, which precedes
/// the next-thread check, which precedes the idle call — a dead process is gone before anything
/// else runs. `dpc_pending`, `reap_pending` and `schedulable` are the loop's three inputs.
pub fn idle_step(dpc_pending: bool, reap_pending: bool, schedulable: bool) -> IdleAction {
    if dpc_pending {
        IdleAction::DrainDpc
    } else if reap_pending {
        IdleAction::Reap
    } else if schedulable {
        IdleAction::SwitchToNext
    } else {
        IdleAction::IdleCall
    }
}

// --- The kernel's idle thread (target) --------------------------------------

#[cfg(target_arch = "x86")]
mod target {
    use super::super::database::IDLE_THREAD;
    use super::super::process::PinnedProcess;
    use super::super::DISPATCHER;
    use super::{idle_step, install, IdleAction};
    use crate::level::{self, At, Dispatch};
    use crate::pcr::pcr;

    /// The kernel's own process record: the idle thread's owner, and the directory base a
    /// cross-process switch to the idle thread loads.
    static IDLE_PROCESS: PinnedProcess = PinnedProcess::new(crate::mem::phys::PhysAddr::ZERO, 0);

    /// The System process's record: the system threads' owner, as Windows 2000's System process
    /// owns its kernel's worker threads, at its base priority 8. It runs in the boot directory, as
    /// the idle process does: a system thread runs under no process of its own.
    static SYSTEM_PROCESS: PinnedProcess = PinnedProcess::new(crate::mem::phys::PhysAddr::ZERO, 8);

    // The boot stack's top, exported by the image's entry point's assembly (boot/mod.rs).
    unsafe extern "C" {
        static boot_stack_top: u8;
    }

    /// Arm the scheduler's resting state: build the dispatcher, bind the idle process to the boot
    /// directory (the one active now), and install the idle thread, at the dispatch level. Call
    /// once, once the interrupt subsystem is up (the raise enables interrupts) and before anything
    /// is schedulable.
    pub(crate) fn boot() {
        let stack_top = core::ptr::addr_of!(boot_stack_top) as u32;
        level::raised::<Dispatch, _>(|dispatch| {
            let mut dispatcher = DISPATCHER.get(dispatch);
            // The idle process owns the boot directory: a switch to the idle thread across a
            // process boundary loads it.
            IDLE_PROCESS
                .get_mut(&mut dispatcher)
                .set_dir_phys(crate::mem::paging::boot_directory_phys());
            SYSTEM_PROCESS
                .get_mut(&mut dispatcher)
                .set_dir_phys(crate::mem::paging::boot_directory_phys());
            // The system threads' records: the table's first, made here from the nonpaged pool,
            // where every thread object's are made with the object.
            for thread in 0..super::super::database::SYSTEM_THREADS {
                dispatcher
                    .ensure_thread(
                        super::super::thread::ThreadId(thread),
                        &crate::slots::KERNEL_PAGES,
                    )
                    .expect("a page for the system threads' records at boot");
            }
            install(IDLE_THREAD, &IDLE_PROCESS, &mut dispatcher, stack_top);
        });
    }

    /// The idle loop: the kernel's resting state once no thread is schedulable. Never returns. The
    /// decision passes run with interrupts masked; the idle call enables them before halting, so
    /// the wake always comes back to an enabled machine.
    pub(crate) fn idle_loop() -> ! {
        loop {
            pcr().mask_interrupts();
            let schedulable =
                level::raised::<Dispatch, _>(|dispatch| DISPATCHER.get(dispatch).has_schedulable());
            match idle_step(
                crate::interrupt::dpc::has_pending(),
                crate::process::reap_pending(),
                schedulable,
            ) {
                IdleAction::DrainDpc => {
                    // The drain may ready a thread: the next pass re-steps.
                    crate::interrupt::dpc::drain();
                }
                IdleAction::Reap => {
                    // On the boot stack and, after the switch from the process's last thread, the
                    // boot address space. The next pass re-steps.
                    crate::process::reap();
                }
                IdleAction::SwitchToNext => {
                    level::raised::<Dispatch, _>(switch_away_from_idle);
                }
                IdleAction::IdleCall => {
                    // The schedulable check ran at the dispatch level, enabled: the lower that
                    // ended it drained what arrived meanwhile, and a thread a DPC readied there
                    // took the standby slot (the processor is idle), which reads without the
                    // dispatcher. Masked from that read on, the halt cannot miss what follows it.
                    if pcr().threads.next().is_some() || crate::interrupt::dpc::has_pending() {
                        continue;
                    }
                    // Enabled through the model, so the flag stays in step with the hardware, and
                    // halted in the same step: the step's decision was taken masked, and nothing
                    // may run between the enable and the halt.
                    pcr().unmask_and_halt();
                }
            }
        }
    }

    /// The switch away from the idle thread, at the dispatch level: select, then switch. The
    /// idle thread resumes here when nothing else is schedulable, and the raise is paid back.
    fn switch_away_from_idle(dispatch: &mut At<Dispatch>) {
        // The step said something was schedulable; if the selection raced empty anyway, this pass
        // simply returns to the loop.
        let mut dispatcher = DISPATCHER.get(dispatch);
        let idle = dispatcher.current().expect("the idle thread runs");
        let selected = dispatcher
            .select_next()
            .filter(|&selected| selected != IDLE_THREAD);
        if let Some(selected) = selected {
            super::super::switch::switch_to(dispatcher.release(), idle, selected);
        }
    }

    /// Whether the processor is on the idle thread, which never blocks: kernel code that may block
    /// (the disk path) checks first. User code never runs on the idle thread — every user context
    /// is a thread of its process.
    pub(crate) fn on_idle_thread() -> bool {
        super::super::try_current_thread() == Some(IDLE_THREAD)
    }

    /// Start a system thread (Windows' PsCreateSystemThread, as small as the kernel needs it): the
    /// record `thread`, one of the dispatcher database's system records that no object names,
    /// attached to the System process, as Windows' system threads are, on a gate stack of its own,
    /// at `priority`, entering `routine` at its first dispatch, at the passive level. It takes a
    /// client id from the processes' and threads' space, as Windows' do (the process listing shows
    /// it). It has no TEB, never enters user mode and never ends: its routine waits for its work
    /// and never returns (the startup stub halts if it does). Readied with interrupts masked,
    /// as a boot's main thread is, so its first switch waits for the idle loop or the next
    /// interrupt. Called at boot, before the allocator's baseline: its stack is the boot's for
    /// good.
    ///
    /// # Panics
    ///
    /// The kernel stack region is full.
    pub(crate) fn start_system_thread(
        thread: super::super::thread::ThreadId,
        routine: extern "C" fn(u32, u32) -> !,
        priority: i8,
    ) {
        let stack = crate::mem::kstacks::create().expect("a system thread's stack is the boot's");
        let thread_id = crate::process::cid::create(crate::process::cid::Named::SystemThread);
        let params = crate::sched::startup::StartParams {
            system_routine: routine as usize as u32,
            start_routine: 0,
            start_context: 0,
            user: None,
        };
        let _masked = pcr().mask_guard();
        level::raised::<Dispatch, _>(|dispatch| {
            let mut dispatcher = DISPATCHER.get(dispatch);
            dispatcher.renew_thread(thread);
            SYSTEM_PROCESS.attach(&mut dispatcher, thread);
            let record = dispatcher.thread_mut(thread);
            record.thread_id = thread_id;
            record.gate_stack = stack;
            record.initial_stack = stack.top();
            record.teb_va = 0;
            record.base_priority = priority;
            record.priority = priority;
            // SAFETY: the thread's `initial_stack` names its freshly mapped, empty kernel-stack
            // slot.
            unsafe { crate::sched::startup::plant(record, &params) };
            dispatcher.make_ready(thread);
        });
    }

    /// The kernel's two process records, the idle process's and the System process's, as the
    /// process listing reads them (`crate::sched::census`): their addresses, pinned for the
    /// kernel's life.
    pub(crate) fn kernel_processes() -> (&'static PinnedProcess, &'static PinnedProcess) {
        (&IDLE_PROCESS, &SYSTEM_PROCESS)
    }
}

#[cfg(target_arch = "x86")]
pub(crate) use target::{boot, idle_loop, kernel_processes, on_idle_thread, start_system_thread};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::database::IDLE_THREAD;
    use crate::sched::testkit::{record, Rec};
    use crate::sched::thread::{Thread, ThreadState};

    fn setup(
        stack_top: u32,
    ) -> (
        Rec<Thread>,
        &'static PinnedProcess,
        crate::sched::testkit::Disp,
    ) {
        let process: &'static PinnedProcess = Box::leak(Box::new(PinnedProcess::new(
            crate::mem::phys::PhysAddr::new(0x0090_0000),
            0,
        )));
        let mut dispatcher = crate::sched::testkit::dispatcher();
        install(IDLE_THREAD, process, &mut dispatcher, stack_top);
        (record(IDLE_THREAD), process, dispatcher)
    }

    // D1: the idle thread's record and install.

    /// The idle thread: priority 0 (never queued — selection reaches it only as the fallback), the
    /// kernel's own process as owner, the boot stack for both stack pointers, no TEB, Running at
    /// install, and the dispatcher holding it as current and idle.
    #[test]
    fn the_idle_thread_record_and_install() {
        const STACK: u32 = 0x8010_0000;
        let (idle, process, mut dispatcher) = setup(STACK);

        assert_eq!(idle.priority(), 0);
        assert_eq!(idle.state(), ThreadState::Running);
        assert_eq!(idle.teb_va(), 0);
        assert_eq!(idle.initial_stack(), STACK);
        assert_eq!(idle.kernel_stack(), STACK);
        // The kernel's own process: base priority 0.
        assert_eq!(process.get(&dispatcher).base_priority(), 0);

        // The dispatcher's install: current, idle flag, and the fallback that selection reaches
        // when nothing is ready.
        assert_eq!(dispatcher.current(), Some(idle.id()));
        assert!(dispatcher.processor_idle());
        assert!(!dispatcher.has_schedulable());
        assert_eq!(dispatcher.select_next(), Some(idle.id()));
        assert!(dispatcher.processor_idle());

        // The idle thread's quantum is never charged (the fallback is exempt).
        assert!(!dispatcher.tick_quantum(idle));
    }

    /// The idle thread's priority field is pinned at 0, the idle process's base: the idle thread is
    /// never queued, so the field has no scheduling effect — it only documents that the thread
    /// never competes.
    #[test]
    fn the_idle_priority_is_pinned_at_zero() {
        let (idle, _process, _dispatcher) = setup(0x8010_0000);
        assert_eq!(idle.priority(), 0);
        assert_eq!(idle.base_priority(), 0);
    }

    // D2: the loop's decision order.

    /// The decision order: the drain precedes the reap, which precedes the next-thread check, which
    /// precedes the idle call — and the idle call is reached only with nothing pending.
    #[test]
    fn the_idle_loop_decision_order() {
        use IdleAction::*;

        // The drain always comes first: a drain may ready a thread, so the check order matters even
        // when every input is set.
        for reap in [false, true] {
            for schedulable in [false, true] {
                assert_eq!(idle_step(true, reap, schedulable), DrainDpc);
            }
        }

        // After the drain: an ended process is torn down before any thread runs.
        assert_eq!(idle_step(false, true, true), Reap);
        assert_eq!(idle_step(false, true, false), Reap);

        // Then the next-thread check, then the idle call.
        assert_eq!(idle_step(false, false, true), SwitchToNext);
        assert_eq!(idle_step(false, false, false), IdleCall);
    }
}
