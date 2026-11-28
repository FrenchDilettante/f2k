//! The wait tests' rig. The same style as the dispatcher tests: kernel objects live at fixed
//! addresses for as long as they are linked, so the rig leaks everything it creates.

use super::{ClockStamp, WaitDisposition, WaitMode, WaitReason, WaitableId, Waiters};
use crate::sched::event::{Event, EventKind};
use crate::sched::list;
use crate::sched::testkit::Rec;
use crate::sched::thread::{Thread, ThreadId, ThreadState};
use crate::status::NtStatus;

/// Run `t` as the processor's current thread.
pub(super) fn run(mut d: crate::sched::testkit::Disp, mut t: Rec<Thread>) {
    d.enter(t.id());
    t.state = ThreadState::Running;
}

/// `t`'s id, as the selection entries answer it.
pub(super) fn some_id(t: Rec<Thread>) -> Option<ThreadId> {
    Some(t.id())
}

pub(super) fn stamp(interrupt_time: u64, tick: u64) -> ClockStamp {
    ClockStamp {
        interrupt_time,
        tick,
    }
}

pub(super) fn event(kind: EventKind, signaled: bool) -> &'static Event {
    let ev = Box::leak(Box::new(Event::new(kind, signaled)));
    ev.init();
    ev
}

/// Block `t` on `object` (with the rig's fixed clock reading), asserting the wait actually
/// parked it.
pub(super) fn block_on(
    mut d: crate::sched::testkit::Disp,
    t: Rec<Thread>,
    object: impl Into<WaitableId>,
    timeout: Option<i64>,
) {
    match d.wait_single(
        t,
        object,
        WaitReason::Executive,
        WaitMode::User,
        false,
        timeout,
        stamp(10_000, 5),
    ) {
        WaitDisposition::Yield => {}
        _ => panic!("expected the wait to park the thread"),
    }
}

/// A completed wait's outcome, with its status.
pub(super) fn complete(status: NtStatus) -> WaitDisposition {
    WaitDisposition::Complete(status)
}

/// The threads parked on `event`, in wait order.
pub(super) fn waiters(event: &Event) -> Vec<ThreadId> {
    let d = crate::sched::testkit::installed();
    list::iter(&*d, Waiters(event.waitable.id()))
        .map(|block| d.block(block).thread)
        .collect()
}
