//! Delivery (the kernel half of KiDeliverApc): special kernel APCs, then normal kernel APCs, on the
//! running thread at its windows; the user queue is delivered in user mode ([`crate::user::apc`]).

use super::super::dispatcher::Dispatcher;
use super::super::list;
use super::super::thread::{ThreadId, ThreadState};
use super::{ApcArgs, ApcId, ApcMode, ApcQueue, KernelRoutine};
use crate::interrupt::irql;
use crate::level::{raised, Dispatch};

impl Dispatcher {
    /// The delivery's step under the dispatcher (the part of Windows 2000's KiDeliverApc that holds
    /// the APC queue lock): take the head of `thread`'s kernel queue for its delivery, unless the
    /// queue is empty, the thread runs attached to another process's address space, or the head
    /// is a normal APC the thread's state gates out — an in-progress normal or a critical region —
    /// the gates the insert's wake arm consults, so a thread that could not be woken for it cannot
    /// run it either. A gated APC stays queued (deferred, not dropped): the region's end, or the
    /// detach, arms its delivery again.
    fn next_kernel_apc(&mut self, thread: ThreadId) -> Option<KernelApc> {
        let queue = ApcQueue {
            thread,
            mode: ApcMode::Kernel,
        };
        let head = list::first(self, queue)?;
        let special = self.apc(head).normal_routine.is_none();
        let record = self.thread(thread);
        if record.attached()
            || (!special && (record.kernel_apc_in_progress || record.kernel_apc_disable != 0))
        {
            return None;
        }
        let args = self.take_queued(queue, head);
        Some(KernelApc {
            apc: head,
            kernel_routine: self.apc(head).kernel_routine,
            special,
            args,
        })
    }

    /// Take the queue's head `apc` off for its delivery, and capture what its routines receive.
    fn take_queued(&mut self, queue: ApcQueue, apc: ApcId) -> ApcArgs {
        list::remove(self, queue, apc);
        let record = self.apc_mut(apc);
        record.inserted = false;
        record.args()
    }
}

/// A kernel APC taken off its queue for delivery: what its routines receive.
struct KernelApc {
    apc: ApcId,
    kernel_routine: KernelRoutine,
    /// No normal half: it runs to completion, ungated.
    special: bool,
    args: ApcArgs,
}

/// Deliver the running thread's queued kernel APCs (the kernel half of Windows 2000's
/// KiDeliverApc), entered at the passive level. The pending flag clears on entry — before any
/// delivery — so an APC arriving during the delivery re-arms for the next window instead of being
/// lost. The delivery runs at the APC level: specials run first and to completion; normals run
/// kernel-routine-then-normal, the normal half lowered back to the passive level, one at a time,
/// gated by an in-progress normal and the thread's critical regions — a gated normal stops the
/// delivery with the queue intact. Each APC is taken off its queue in a borrow of the dispatcher
/// that ends before its routines run. The user queue is not delivered here: a user APC runs in
/// user mode (see [`crate::user::apc`]).
pub fn deliver_kernel_apcs() -> ApcDelivery {
    let pcr = crate::pcr::pcr();
    let thread = super::super::current_thread();
    raised::<Dispatch, _>(|dispatch| {
        super::super::DISPATCHER
            .get(dispatch)
            .thread_mut(thread)
            .kernel_apc_pending = false
    });
    let mut entered = pcr.raise(irql::APC);
    debug_assert_eq!(
        entered.level(),
        irql::PASSIVE,
        "kernel APCs deliver from passive"
    );

    while let Some(KernelApc {
        apc,
        kernel_routine,
        special,
        mut args,
    }) = raised::<Dispatch, _>(|dispatch| {
        super::super::DISPATCHER
            .get(dispatch)
            .next_kernel_apc(thread)
    }) {
        // A special's normal half is the none it was made with; whatever its kernel routine writes
        // into the slots is discarded.
        kernel_routine(apc, &mut args);
        if special {
            continue;
        }
        if let Some(normal) = args.normal_routine {
            raised::<Dispatch, _>(|dispatch| {
                super::super::DISPATCHER
                    .get(dispatch)
                    .thread_mut(thread)
                    .kernel_apc_in_progress = true
            });
            // The normal half runs at the passive level the delivery was entered from.
            pcr.lower(entered);
            normal(
                thread,
                args.normal_context,
                args.system_argument1,
                args.system_argument2,
            );
            // A normal routine may block — the suspend APC's does. On the target the call does not
            // return until the thread is woken and running again; in the host model the park is
            // observable and the delivery's driver continues it, at the passive level (see
            // [`resume_kernel_apcs`]).
            if raised::<Dispatch, _>(|dispatch| {
                super::super::DISPATCHER.get(dispatch).thread(thread).state == ThreadState::Waiting
            }) {
                return ApcDelivery::Parked;
            }
            entered = pcr.raise(irql::APC);
        }
        raised::<Dispatch, _>(|dispatch| {
            super::super::DISPATCHER
                .get(dispatch)
                .thread_mut(thread)
                .kernel_apc_in_progress = false
        });
    }
    pcr.lower(entered);
    ApcDelivery::Delivered
}

/// The parked delivery's continuation, host model only: the thread parked inside a normal routine
/// (its wait completed and its driver made it current again); finish the arm — in-progress clears,
/// and the queue loop resumes. On the target the parked delivery resumes by returning from the
/// normal routine; nothing calls this.
#[cfg(not(target_arch = "x86"))]
pub fn resume_kernel_apcs() {
    let thread = super::super::current_thread();
    raised::<Dispatch, _>(|dispatch| {
        super::super::DISPATCHER
            .get(dispatch)
            .thread_mut(thread)
            .kernel_apc_in_progress = false
    });
    // The remaining queue: a second normal routine may park again; the driver continues likewise.
    let _ = deliver_kernel_apcs();
}

/// Deliver the running thread's pending kernel APCs at a delivery point: the interrupt-exit and
/// service-boundary windows (after the dispatch decision), both context-switch tails (before the
/// parked caller reads its wait status), and a fresh thread's startup. A no-op when nothing is
/// pending, and above the passive level: a thread at the APC level (a short lock's holder, or a
/// delivery already running) is not interrupted for its APCs, which wait for the next window at
/// the passive level.
pub(crate) fn deliver_pending_apcs() {
    let Some(thread) = super::super::try_current_thread() else {
        return;
    };
    if crate::pcr::pcr().current() != irql::PASSIVE {
        return;
    }
    if !raised::<Dispatch, _>(|dispatch| {
        super::super::DISPATCHER
            .get(dispatch)
            .thread(thread)
            .kernel_apc_pending
    }) {
        return;
    }
    let _ = deliver_kernel_apcs();
}

/// What a delivery did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ApcDelivery {
    /// The delivery ran to its end: the queue drained or a gated normal stopped it.
    Delivered,
    /// The delivery parked inside a normal routine (host model: the wait entry returned with the
    /// thread Waiting; its driver continues with [`resume_kernel_apcs`]). The in-progress flag
    /// stays set while parked.
    Parked,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::apc::rig::*;
    use crate::sched::testkit::{dispatcher, process, thread};

    // --- Group D: delivery -----------------------------------------------------

    /// D1: the pending flag clears on entry, before any delivery — a routine arriving during the
    /// delivery re-arms for the next window instead of being lost.
    #[test]
    fn the_pending_flag_clears_on_entry() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let apc = special(t);
        d.queue_apc(apc, 0, 0, 0);

        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert_eq!(recorded_calls(), vec!["kernel:pending-clear"]);
        assert!(queued(t).is_empty());
        assert!(!t.kernel_apc_pending);
    }

    /// D1b: a window opens for kernel APCs only at the passive level: a thread at the APC level (a
    /// short lock's holder) keeps its APCs queued and armed, and the first window after it lowers
    /// delivers them.
    #[test]
    fn kernel_apcs_wait_for_the_passive_level() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let apc = special(t);
        d.queue_apc(apc, 0, 0, 0);

        let pcr = crate::pcr::pcr();
        let entered = pcr.raise(irql::APC);
        deliver_pending_apcs();
        assert!(
            recorded_calls().is_empty(),
            "nothing runs above the passive level"
        );
        assert_eq!(queued(t), vec![apc.id()]);
        assert!(t.kernel_apc_pending);

        pcr.lower(entered);
        deliver_pending_apcs();
        assert_eq!(recorded_calls(), vec!["kernel:pending-clear"]);
        assert!(queued(t).is_empty());
        assert_eq!(pcr.current(), irql::PASSIVE);
    }

    /// D2: specials deliver first, in queue order, ahead of every normal queued before them.
    #[test]
    fn specials_deliver_first() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let n1 = normal(t);
        let s1 = special(t);
        let s2 = special(t);
        d.queue_apc(n1, 0, 0, 0);
        d.queue_apc(s1, 0, 0, 0);
        d.queue_apc(s2, 0, 0, 0);

        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert_eq!(
            recorded_calls(),
            vec![
                "kernel:pending-clear",
                "kernel:pending-clear",
                "kernel:pending-clear",
                "normal"
            ]
        );
    }

    /// D3: the normal arm's order and bracket — the kernel routine first, then the normal routine
    /// with the in-progress flag set inside it and cleared after, the captured arguments received.
    #[test]
    fn the_normal_arm_brackets_the_normal_routine() {
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let apc = normal(t);
        d.queue_apc(apc, 0x11, 0x22, 0);

        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert_eq!(recorded_calls(), vec!["kernel:pending-clear", "normal"]);
        assert_eq!(
            recorded_arguments(),
            vec![0x11],
            "the first captured argument"
        );
        assert!(!t.kernel_apc_in_progress, "the bracket closed");
        assert!(queued(t).is_empty());
    }

    /// A kernel routine may cancel the normal half through the in-out slots.
    #[test]
    fn a_kernel_routine_may_cancel_the_normal_half() {
        fn cancel_normal(_apc: ApcId, args: &mut ApcArgs) {
            args.normal_routine = None;
        }
        let mut d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let mut apc = crate::sched::testkit::apc();
        apc.init(t, cancel_normal, Some(recording_normal), ApcMode::Kernel, 0);
        d.queue_apc(apc, 0, 0, 0);

        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert!(
            recorded_calls().is_empty(),
            "no routine with a recorder ran"
        );
        assert!(queued(t).is_empty());
    }

    /// D4: the normal arm's gates stop the delivery with the queue intact — deferred, not dropped.
    #[test]
    fn the_normal_arm_gates_stop_the_delivery() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        let gated = normal(t);
        d.queue_apc(gated, 0, 0, 0);

        t.kernel_apc_disable = 1;
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert!(recorded_calls().is_empty(), "nothing ran");
        assert!(gated.inserted(), "the queue is intact");
        assert!(!t.kernel_apc_pending, "the entry flag was still cleared");

        t.kernel_apc_disable = 0;
        t.kernel_apc_in_progress = true;
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert!(recorded_calls().is_empty());

        // Ungated: the deferred APC delivers.
        t.kernel_apc_in_progress = false;
        t.kernel_apc_pending = true;
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert_eq!(recorded_calls(), vec!["kernel:pending-clear", "normal"]);
    }

    /// D5: the queue-empty stop, the armed-empty-flag no-op, and the special delivering ahead of a
    /// gated normal (the gate is per entry, not global).
    #[test]
    fn delivery_stops_on_the_empty_queue_and_gates_per_entry() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);

        // The armed flag over an empty queue: a no-op.
        t.kernel_apc_pending = true;
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert!(!t.kernel_apc_pending);

        // A special behind a gated normal: the special delivers, the normal stays queued.
        let gated = normal(t);
        let s1 = special(t);
        d.queue_apc(gated, 0, 0, 0);
        d.queue_apc(s1, 0, 0, 0);
        t.kernel_apc_disable = 1;
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert_eq!(
            recorded_calls(),
            vec!["kernel:pending-clear"],
            "only the special ran"
        );
        assert!(gated.inserted());
        assert!(queued(t).len() == 1);
    }

    /// D6: the kernel delivery leaves the user queue alone — a user APC queued with its pending
    /// flag set delivers nothing here (its delivery is in user mode), its queue untouched.
    #[test]
    fn nothing_delivers_a_user_apc() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        let mut apc = crate::sched::testkit::apc();
        apc.init(
            t,
            recording_kernel,
            Some(recording_normal),
            ApcMode::User,
            0,
        );
        d.queue_apc(apc, 0, 0, 0);
        t.user_apc_pending = true;

        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert!(recorded_calls().is_empty(), "no user routine ran");
        assert!(apc.inserted(), "the user queue is untouched");
        assert!(t.user_apc_pending, "the armed flag stays");
    }

    /// G2c: the outermost critical region's end arms the delivery of the normal APCs it held off
    /// (KeLeaveCriticalRegion), so the next window runs them; an inner region's end, or one with
    /// nothing queued, arms nothing.
    #[test]
    fn leaving_a_region_arms_what_it_held_off() {
        let mut d = dispatcher();
        let p = process(8);
        let mut t = thread(p);
        run(d, t);
        t.enter_critical_region();
        t.enter_critical_region();
        let held = normal(t);
        d.queue_apc(held, 0, 0, 0);
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert!(recorded_calls().is_empty(), "held off by the region");
        assert!(!t.kernel_apc_pending);

        assert!(!t.leave_critical_region(), "the inner region");
        assert!(!t.kernel_apc_pending);
        assert!(
            t.leave_critical_region(),
            "the outermost, with an APC held off"
        );
        assert!(t.kernel_apc_pending);
        deliver_pending_apcs();
        assert_eq!(recorded_calls(), vec!["kernel:pending-clear", "normal"]);
    }

    /// G2d: a scope attached to another process's address space holds the thread's kernel APCs
    /// off, specials included (Windows 2000 keeps them in the thread's saved APC state); the
    /// detach arms their delivery again.
    #[test]
    fn an_attached_scope_holds_kernel_apcs_off() {
        let mut d = dispatcher();
        let p = process(8);
        let other = process(8);
        let t = thread(p);
        run(d, t);
        // SAFETY: a leaked test record, live for the test.
        assert!(unsafe { d.attach_space(t.id(), other) }.is_some());
        let apc = special(t);
        d.queue_apc(apc, 0, 0, 0);
        assert_eq!(deliver_kernel_apcs(), ApcDelivery::Delivered);
        assert!(recorded_calls().is_empty(), "held off by the scope");
        assert!(apc.inserted());

        d.detach_space(t.id());
        assert!(t.kernel_apc_pending, "the detach arms the delivery");
        deliver_pending_apcs();
        assert_eq!(recorded_calls(), vec!["kernel:pending-clear"]);
    }
}
