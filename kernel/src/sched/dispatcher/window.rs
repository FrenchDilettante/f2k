//! The dispatch window (Windows 2000's DISPATCH software interrupt): the decision on a pending
//! request and the switch it delivers, at the interrupt exit, the service boundary and a lower.

use super::{slots, Dispatcher};
use crate::sched::thread::ThreadId;
#[cfg(target_arch = "x86")]
use crate::{
    level::{At, Dispatch},
    sched::thread::ThreadState,
};

impl Dispatcher {
    /// The dispatch window's decision: consume a pending request (the tick's quantum end first,
    /// else a standby arrival) and, when another thread should run, re-ready the running thread
    /// (its displacement flag picks head or tail) and return the switch target; none when it keeps
    /// the processor. The request is cleared before the quantum decision, which re-verifies the
    /// quantum, so a stale request costs nothing and one re-armed mid-window survives.
    pub fn dispatch_target(&mut self) -> Option<ThreadId> {
        if slots().take_quantum_end() {
            self.quantum_end();
        }
        let current = self.current();
        let target = self
            .next_thread()
            .filter(|&target| Some(target) != current)?;
        // The target leaves the standby slot; the switch enters it.
        self.set_next(None);
        // The displaced thread goes back on the ready ladder — unless it is the idle thread, which
        // is never queued: selection reaches it only as the fallback.
        if let Some(current) = current.filter(|&current| Some(current) != self.idle_thread()) {
            self.make_ready(current);
        }
        Some(target)
    }
}

/// Deliver a pending dispatch request at a dispatch point: the interrupt exit (after the deferred
/// work) and the service boundary. The window opens only below the dispatch level (a request armed
/// inside an open window waits for the window's own lower); the decision runs at the dispatch
/// level, so a clock interrupt landing in it cannot drain or deliver on top of it. A switch leaves
/// the calling frames on the thread's kernel stack, to unwind untouched when it is resumed.
///
/// The window then delivers the running thread's pending kernel APCs, after the dispatch decision
/// as on the interrupt exit (the dispatch request outranks the APC request on the way down): the
/// running thread's own when nothing switched, the resumed thread's when the switch came back.
#[cfg(target_arch = "x86")]
pub fn deliver_pending() {
    if crate::level::dispatch_entry(switch_if_requested).is_none() {
        return;
    }
    // The running thread's timeline, at the level the window opened at: a kernel APC queued on
    // it while it was off the processor runs now, before its interrupted frames unwind.
    crate::sched::apc::deliver_pending_apcs();
}

/// The dispatch decision, at the dispatch level: switch to the thread the decision names, if any
/// (see [`Dispatcher::dispatch_target`]). Returns whether it switched; the thread is running
/// again either way.
#[cfg(target_arch = "x86")]
fn switch_if_requested(dispatch: &mut At<Dispatch>) -> bool {
    let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
    let running = dispatcher.current();
    // The idle thread decides in its own loop (Windows 2000's KiIdleLoop swaps to the next thread
    // itself): the drain, the reap of an ended process, then the switch; switching here would
    // leave the ended process waiting for the next idle. The standby thread waits for that pass.
    if running.is_some() && running == dispatcher.idle_thread() {
        return false;
    }
    // A retired thread runs on to its exit's own switch, which selects the next thread itself
    // (Windows 2000's terminating thread holds the dispatcher from its signal to the swap): its
    // record may be renewed once it is off the processor, and its process torn down.
    if running.is_some_and(|thread| dispatcher.thread(thread).state() == ThreadState::Terminated) {
        return false;
    }
    let Some(target) = dispatcher.dispatch_target() else {
        return false;
    };
    let running = running.expect("a dispatch window runs on a thread");
    crate::sched::switch::switch_to(dispatcher, running, target);
    true
}

/// What a lower from the dispatch level or above to below it runs (Windows 2000's DISPATCH
/// software interrupt, fired as KeLowerIrql drops the level): the DPCs queued meanwhile, then, when
/// the level reached runs with interrupts enabled, a dispatch decision requested meanwhile (a
/// quantum a tick ended, a thread readied above the running one). A caller lowering to a masked
/// level is not preemptible there: its own dispatch point decides (the service boundary, a wait, an
/// interrupt window). Kernel APCs wait for their own delivery points.
///
/// The work's own raises lower without coming back here: a switch is followed by another look, so
/// what arrived while this thread was away is not left for the next interrupt.
pub fn dispatch_on_lower() {
    let pcr = crate::pcr::pcr();
    loop {
        crate::interrupt::dpc::drain();
        if !pcr.interrupts_enabled() || !pcr.threads.dispatch_requested() {
            return;
        }
        if !switched_on_request() {
            return;
        }
    }
}

/// The lower's dispatch decision: whether it switched (and so another look is due).
#[cfg(target_arch = "x86")]
fn switched_on_request() -> bool {
    crate::level::dispatch_entry(switch_if_requested) == Some(true)
}

/// The host has no switch: a requested decision is left alone.
#[cfg(not(target_arch = "x86"))]
fn switched_on_request() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use crate::sched::apc::{ApcArgs, ApcDelivery, ApcMode};
    use crate::sched::dispatcher::rig::{charge_tick, id_of, quantum_end_requested, run};
    use crate::sched::dispatcher::slots;
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;
    use crate::sched::{QUANTUM_RESET, QUANTUM_TICK, REALTIME_BASE};

    /// B5: the disable-quantum realtime exemption lives in the decision, not in the charge — the
    /// request is armed, then consumed to a refusal: the quantum refills to the maximum and nobody
    /// is selected.
    #[test]
    fn the_realtime_exemption_refuses_at_the_decision() {
        let mut d = dispatcher();
        let p = process(20);
        unsafe { (*p).disable_quantum = true };
        let rt = thread(p);
        run(d, rt);
        assert!(rt.priority() >= REALTIME_BASE);

        // A ready equal stays queued through the whole sequence.
        let other = thread(p);
        d.make_ready(other);
        assert!(d.next_thread().is_none(), "an equal arrival never requests");

        charge_tick();
        charge_tick();
        assert!(quantum_end_requested(), "the charge itself is not exempted");
        assert!(
            d.dispatch_target().is_none(),
            "the exemption refuses the switch"
        );
        assert_eq!(rt.quantum(), i8::MAX);
        assert_eq!(
            other.state,
            ThreadState::Ready,
            "the queued equal is untouched"
        );
    }

    // --- The delivery decision --------------------------------------------

    /// C1: a quantum end with a better thread switches, and the displaced running thread requeues
    /// at the tail — a round-robined thread keeps its turn order among equals.
    #[test]
    fn a_quantum_end_switches_to_the_equal_and_requeues_at_the_tail() {
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        run(d, a);
        let b = thread(p);
        d.make_ready(b); // queued at 8

        charge_tick();
        charge_tick();
        let target = d.dispatch_target();
        assert!(target == id_of(b), "the round-robin look finds the equal");
        assert!(d.next_thread().is_none(), "the target leaves the slot");
        assert_eq!(
            b.state,
            ThreadState::Standby,
            "the caller enters the target"
        );
        assert_eq!(a.state, ThreadState::Ready);
        assert!(!a.preempted, "the quantum-end path flags nobody");
        // The tail requeue: the selection order keeps the round-robin's FIFO among equals.
        assert!(d.find_ready(0) == id_of(a));
    }

    /// C1's strictly-higher variant: the quantum-end loser still requeues at the tail even when a
    /// strictly higher thread had taken the slot — the quantum decision clears the displacement
    /// flag before the requeue spends it.
    #[test]
    fn a_quantum_end_clears_the_displacement_before_the_requeue() {
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        run(d, a);
        // A queued equal gives the tail requeue something to fall behind.
        let queued = thread(p);
        d.make_ready(queued);
        let mut higher = thread(p);
        higher.priority = 12;
        higher.base_priority = 12;
        d.make_ready(higher); // takes the slot, flags a
        assert!(a.preempted);

        charge_tick();
        charge_tick();
        let target = d.dispatch_target();
        assert!(target == id_of(higher));
        assert!(!a.preempted, "the decision cleared the flag");
        // The tail requeue: the queued equal keeps its place ahead.
        assert!(d.find_ready(0) == id_of(queued));
        assert!(d.find_ready(0) == id_of(a));
    }

    /// C1b: the same displacement when the quantum end also decays the priority: the decay leaves
    /// the standby in place, and the thread still requeues behind the equal at its new level — the
    /// earlier arrival's preemption mark does not put it at the head.
    #[test]
    fn a_decaying_quantum_end_still_requeues_at_the_tail() {
        let mut d = dispatcher();
        let p = process(8);
        let mut a = thread(p);
        a.priority = 10; // boosted above its base of 8
        run(d, a);
        let mut equal = thread(p);
        equal.priority = 9;
        d.make_ready(equal);
        let mut higher = thread(p);
        higher.priority = 12;
        higher.base_priority = 12;
        d.make_ready(higher); // takes the slot, flags a
        assert!(a.preempted);

        charge_tick();
        charge_tick();
        let target = d.dispatch_target();
        assert!(target == id_of(higher));
        assert_eq!(a.priority(), 9, "the quantum end decayed one step");
        assert!(!a.preempted);
        assert!(d.find_ready(0) == id_of(equal));
        assert!(d.find_ready(0) == id_of(a));
    }

    /// C1c: a thread readied while the idle thread runs is switched to at the window, and the idle
    /// thread is not queued behind it: it stays the fallback, off every ready list.
    #[test]
    fn the_window_never_queues_the_idle_thread() {
        let mut d = dispatcher();
        let p = process(8);
        let idle_process = process(0);
        let mut idle = thread(idle_process);
        idle.state = ThreadState::Running;
        d.install_idle_thread(idle.id());
        let woken = thread(p);
        d.make_ready(woken); // takes the idle processor: the standby slot

        let target = d.dispatch_target();
        assert!(target == id_of(woken));
        assert_eq!(d.ready_summary, 0, "the idle thread is not on ready list 0");
        assert!(!d.has_schedulable());
        assert_eq!(
            idle.state(),
            ThreadState::Running,
            "untouched until the switch"
        );
    }

    /// C2: a request with no better thread is consumed to a refusal — the thread keeps the
    /// processor with a fresh quantum.
    #[test]
    fn a_request_with_no_better_thread_is_a_refusal() {
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        run(d, a);

        charge_tick();
        charge_tick();
        assert!(d.dispatch_target().is_none());
        assert!(!quantum_end_requested());
        assert_eq!(a.quantum(), QUANTUM_RESET);
        assert_eq!(
            a.state,
            ThreadState::Running,
            "the thread keeps the processor"
        );
    }

    /// C3: a strictly-higher standby — the shape a drained deferred-work routine leaves — switches
    /// mid-quantum, with the displaced thread requeued at the head.
    #[test]
    fn a_standby_from_the_drained_work_switches_at_the_head_requeue() {
        let mut d = dispatcher();
        let p = process(8);
        let mut a = thread(p);
        run(d, a);
        a.set_quantum(QUANTUM_RESET - QUANTUM_TICK); // mid-quantum

        // A queued equal gives the head requeue something to be ahead of.
        let queued = thread(p);
        d.make_ready(queued);

        // The drain's effect: a strictly higher thread readied.
        let mut woken = thread(p);
        woken.priority = 12;
        woken.base_priority = 12;
        d.make_ready(woken);
        assert!(d.next_thread() == id_of(woken));

        let target = d.dispatch_target();
        assert!(target == id_of(woken));
        assert!(!quantum_end_requested(), "no quantum was involved");
        // The displaced thread went to the head of its queue.
        assert!(d.find_ready(0) == id_of(a));
        assert!(d.find_ready(0) == id_of(queued));
    }

    /// C4: the window's order — the drained work first, then the quantum decision — is what lets an
    /// equal readied by the drain win the round-robin look in the same window.
    #[test]
    fn the_window_sees_what_the_drain_readied() {
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        run(d, a);
        charge_tick();
        charge_tick(); // the quantum ends, the request arms

        // The drained work readies an equal — after the request, before the decision.
        let s = thread(p);
        d.make_ready(s);

        let target = d.dispatch_target();
        assert!(
            target == id_of(s),
            "the post-drain table feeds the decision"
        );
        assert!(d.next_thread().is_none());
    }

    /// C5: the decision is frame-agnostic — it consults thread state alone; the interrupted frame's
    /// mode is not an input (the entry takes none).
    #[test]
    fn the_decision_reads_thread_state_alone() {
        // The decision is reached from whatever context the window opened in; the entry's only
        // inputs are the dispatcher's own state, so every context decides identically.
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        run(d, a);
        let b = thread(p);
        d.make_ready(b);
        charge_tick();
        charge_tick();
        assert!(d.dispatch_target() == id_of(b));
    }

    // --- The request lifecycle --------------------------------------------

    /// D1: the request is cleared before the decision runs — the consumption is unconditional,
    /// refusal included.
    #[test]
    fn the_request_is_cleared_before_the_decision() {
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        run(d, a);
        charge_tick();
        charge_tick();
        assert!(quantum_end_requested());
        assert!(d.dispatch_target().is_none());
        assert!(
            !quantum_end_requested(),
            "even a refused request is consumed"
        );
    }

    /// D2: the request is edge-armed per quantum end — only an end arms it, only a window consumes
    /// it, and nothing merges or queues in between.
    #[test]
    fn the_request_is_edge_armed_and_window_consumed() {
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        run(d, a);

        charge_tick();
        assert!(
            !quantum_end_requested(),
            "a mid-quantum charge arms nothing"
        );
        charge_tick();
        assert!(quantum_end_requested());
        // A second end (a charge landing on the exhausted quantum mid-window) merges into the same
        // one-bit request.
        charge_tick();
        assert!(quantum_end_requested());
        assert!(d.dispatch_target().is_none());
        assert!(!quantum_end_requested(), "one bit, one consumption");

        // The next cycle arms fresh.
        charge_tick();
        charge_tick();
        assert!(quantum_end_requested());
    }

    /// D3: a stale request — one that outlived the window it armed (the quantum was reset before
    /// the window ran) — is consumed to a no-op: the decision re-verifies the quantum.
    #[test]
    fn a_stale_request_is_consumed_to_a_no_op() {
        let mut d = dispatcher();
        let p = process(8);
        let a = thread(p);
        run(d, a);
        let b = thread(p);
        d.make_ready(b);

        // A's quantum is positive (fresh), but a request is pending — the stale shape.
        slots().request_quantum_end();
        assert!(
            d.dispatch_target().is_none(),
            "the decision re-verifies, not trusts"
        );
        assert_eq!(
            a.state,
            ThreadState::Running,
            "the quantum's owner keeps the processor"
        );
        assert_eq!(
            b.state,
            ThreadState::Ready,
            "the queued equal is not stolen"
        );
    }

    // --- The service-boundary delivery ------------------------------------

    /// E1 (with F2's composition): a service that raises a ready thread above the caller leaves the
    /// request pending, and the boundary check delivers it — the caller is requeued at the head,
    /// having been displaced by a strictly higher thread.
    #[test]
    fn the_boundary_check_delivers_the_service_request() {
        let mut d = dispatcher();
        let p = process(8);
        let main = thread(p);
        run(d, main);
        let child = thread(p);
        d.make_ready(child); // queued at 8

        // The service's kernel work: raise the child above the caller.
        d.set_base_priority(child, 1);
        assert!(d.next_thread() == id_of(child), "the raise requests");
        assert!(main.preempted);

        // The boundary check: the same decision, no quantum involved.
        let target = d.dispatch_target();
        assert!(target == id_of(child));
        assert!(d.next_thread().is_none());
        // The displaced caller requeues at the head: its displacement flag decides head vs tail.
        assert!(d.find_ready(0) == id_of(main));
    }

    /// E2: with nothing pending, the check is a free no-op — no thread's state, quantum, or queue
    /// position moves.
    #[test]
    fn the_boundary_check_without_a_request_is_a_no_op() {
        let mut d = dispatcher();
        let p = process(8);
        let main = thread(p);
        run(d, main);
        let equal = thread(p);
        d.make_ready(equal); // equal: queued, no request

        assert!(d.dispatch_target().is_none());
        assert_eq!(main.state, ThreadState::Running);
        assert_eq!(main.quantum(), QUANTUM_RESET);
        assert_eq!(equal.state, ThreadState::Ready);
        assert!(d.next_thread().is_none());
    }

    // --- The APC delivery window's order ----------------------------------

    thread_local! {
        static APC_KERNEL_ROUTINE_RAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn apc_kernel_routine(_apc: crate::sched::apc::ApcId, _args: &mut ApcArgs) {
        APC_KERNEL_ROUTINE_RAN.with(|ran| ran.set(true));
    }

    /// D7: the window's order — the dispatch decision (the quantum end, then the standby arrival)
    /// runs first, and the kernel-APC delivery applies to the thread the decision left current. A
    /// switch hands delivery to the resumed thread's own tail; the window never delivers on the
    /// outgoing thread.
    #[test]
    fn the_window_decides_the_dispatch_before_delivering_apcs() {
        // With a dispatch request pending and an equal-priority thread ready, the quantum-end
        // round-robin selects it: the decision's target is the switch's, and the running thread's
        // armed APC stays armed — the target delivers at its own resume tail, not here.
        let mut d = dispatcher();
        let p = process(8);
        let mut main = thread(p);
        run(d, main);
        let equal = thread(p);
        d.make_ready(equal);
        let mut apc = crate::sched::testkit::apc();
        apc.init(main, apc_kernel_routine, None, ApcMode::Kernel, 0);
        assert!(d.queue_apc(apc, 0, 0, 0));
        // The tick's quantum-end request: a charge that runs the quantum out arms the flag.
        main.set_quantum(0);
        charge_tick();

        let target = d.dispatch_target();
        assert_eq!(target, id_of(equal), "the decision switched");
        assert!(
            main.kernel_apc_pending,
            "the outgoing thread's APC is the resumed tail's, not the window's"
        );
        assert!(
            !APC_KERNEL_ROUTINE_RAN.with(|ran| ran.get()),
            "nothing delivered on the outgoing thread"
        );

        // Without a dispatch request, the window delivers on the current thread directly: the
        // decision leaves no target, and the armed APC runs here.
        let mut d = dispatcher();
        let p = process(8);
        let solo = thread(p);
        run(d, solo);
        let mut apc = crate::sched::testkit::apc();
        apc.init(solo, apc_kernel_routine, None, ApcMode::Kernel, 0);
        assert!(d.queue_apc(apc, 0, 0, 0));

        assert!(d.dispatch_target().is_none(), "no request, no target");
        assert_eq!(
            crate::sched::apc::deliver_kernel_apcs(),
            ApcDelivery::Delivered
        );
        assert!(
            APC_KERNEL_ROUTINE_RAN.with(|ran| ran.get()),
            "the window delivered the armed APC on the current thread"
        );
        assert!(!solo.kernel_apc_pending);
    }
}
