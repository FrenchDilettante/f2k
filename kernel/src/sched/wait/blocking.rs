//! The running thread's wait: the blocking core every wait shares (one dispatch-level window from
//! the satisfaction test to the switch, the dispatcher lock held across it), the switch away, and
//! the replay of a wait a kernel APC broke, its deadline preserved.

use super::{ClockStamp, WaitDisposition};
#[cfg(target_arch = "x86")]
use super::{WaitMode, WaitReason, WaitableId};
use crate::level::{At, Dispatch};
use crate::sched::dispatcher::Dispatcher;
use crate::sched::thread::{Thread, ThreadId};
use crate::status::STATUS_KERNEL_APC;

/// Block the running thread from kernel code on `object`, with an optional timeout (100 ns units,
/// relative), and return the wait's status (see [`wait_current_with`]). A kernel APC breaks the
/// wait; the replay re-plants from the due the first attempt recorded.
#[cfg(target_arch = "x86")]
pub fn wait_current_for(
    object: WaitableId,
    reason: WaitReason,
    timeout: Option<i64>,
) -> crate::status::NtStatus {
    wait_current_with(|dispatcher, thread, stamp, replay| {
        let timeout = replay_timeout(
            dispatcher.thread(thread),
            replay,
            timeout,
            stamp.interrupt_time,
        );
        dispatcher.wait_for(
            thread,
            object,
            reason,
            WaitMode::Kernel,
            false,
            timeout,
            stamp,
        )
    })
}

/// The remaining interval from `now` to `due`, wrap-safe: a due already past reads as a negative
/// interval, which the entries' wrapping due-time arithmetic turns back into the same past due —
/// and the timer insert refuses it. This is how a replayed wait keeps its deadline.
pub(crate) fn replay_interval(due: u64, now: u64) -> i64 {
    due.wrapping_sub(now) as i64
}

/// What a replaying wait re-plants with: the remaining interval to the due its first attempt
/// recorded (the thread's timer holds it; the wake's cancellation leaves it in place), the original
/// timeout on a first attempt, or none for an untimed wait. A timed wait's deadline never slips
/// across a delivery.
pub(crate) fn replay_timeout(
    thread: &Thread,
    replay: bool,
    timeout: Option<i64>,
    now: u64,
) -> Option<i64> {
    if !replay {
        timeout
    } else if timeout.is_some() {
        Some(replay_interval(thread.timer.due_time, now))
    } else {
        None
    }
}

/// The blocking core every wait shares: run `start` — it either satisfies the wait at once or parks
/// the thread — and after a park, read the wake's status, replaying the wait when a kernel APC
/// broke it. A start that completes with STATUS_KERNEL_APC has not waited at all: a kernel APC is
/// pending at the wait's entry, and `resumed` delivers it before the wait is tried again (Windows
/// 2000's waits lower to deliver a pending kernel APC before they block). Returns the wait's
/// completion status.
///
/// Each attempt is one window at the dispatch level, as Windows 2000's waits hold the dispatcher
/// from the test to the switch: the clock's reading (`stamp_of`) and `start` run with interrupts
/// masked, so no tick on this processor moves the clock under the start's due-time verdict (see
/// [`Dispatcher::insert_timer`], and its phase-4 note); then `park` switches away, in the same
/// window, so nothing wakes the thread between its park and its switch. No borrow lives across the
/// switch: other threads change the dispatcher before it returns, so the status is read afresh.
/// `resumed` runs once the window has lowered back to the wait's level, on the resumed thread: the
/// wait-exit APC delivery, before the replay test, so a replay re-enters `start` with the
/// delivery's work done.
pub(crate) fn wait_with_replay(
    mut stamp_of: impl FnMut(&mut At<Dispatch>) -> ClockStamp,
    mut start: impl FnMut(&mut Dispatcher, ThreadId, ClockStamp, bool) -> WaitDisposition,
    mut park: impl FnMut(&mut At<Dispatch>),
    mut resumed: impl FnMut(),
) -> crate::status::NtStatus {
    let thread = crate::sched::current_thread();
    let mut replay = false;
    loop {
        let disposition = crate::level::raised::<Dispatch, _>(|dispatch| {
            let disposition = {
                let _masked = crate::pcr::pcr().mask_guard();
                let stamp = stamp_of(dispatch);
                start(
                    &mut crate::sched::DISPATCHER.get(dispatch),
                    thread,
                    stamp,
                    replay,
                )
            };
            if matches!(disposition, WaitDisposition::Yield) {
                park(dispatch);
            }
            disposition
        });
        match disposition {
            // Not waited: the delivery first, then the same attempt again (its timeout untouched,
            // as nothing parked).
            WaitDisposition::Complete(STATUS_KERNEL_APC) => resumed(),
            WaitDisposition::Complete(status) => return status,
            WaitDisposition::Yield => {
                resumed();
                // Other threads ran inside the park: read the (now resumed) thread's status.
                let status = crate::level::raised::<Dispatch, _>(|dispatch| {
                    crate::sched::DISPATCHER
                        .get(dispatch)
                        .thread(thread)
                        .wait_status()
                });
                if status != STATUS_KERNEL_APC {
                    return status;
                }
                // The wake was for a kernel APC: replay the wait against whatever changed while
                // the delivery ran.
                replay = true;
            }
        }
    }
}

/// Block the running thread through `start`, the wait entry (it either satisfies the wait at once
/// or parks the thread), and return the wait's status — replaying the wait whenever a kernel APC
/// breaks it, with the deadline preserved. `start` is handed the dispatcher and the running
/// thread's id. Interrupts are masked from the entry on, as in the syscall gate, and the dispatch
/// level holds every signal off from the start to the switch (see [`wait_with_replay`]); the switch
/// resumes here on the wake, and the interrupt flag is put back as the call found it. The idle
/// thread cannot block, so calling this on it is a contract violation.
#[cfg(target_arch = "x86")]
pub fn wait_current_with(
    mut start: impl FnMut(&mut Dispatcher, ThreadId, ClockStamp, bool) -> WaitDisposition,
) -> crate::status::NtStatus {
    assert!(
        !crate::sched::idle::on_idle_thread(),
        "the idle thread cannot block"
    );
    let pcr = crate::pcr::pcr();
    let masked = pcr.mask_guard();
    // The level the wait is entered at — the APC break's gate. Every F2K wait enters at the
    // passive level; the field keeps the gate armed for any future raised-level wait.
    let wait_level = pcr.current();
    let status = wait_with_replay(
        |dispatch| {
            crate::interrupt::clock::read_at(dispatch, crate::interrupt::clock::Clock::stamp)
        },
        |dispatcher, thread, stamp, replay| {
            let record = dispatcher.thread_mut(thread);
            record.wait_irql = wait_level;
            // A kernel APC queued while the thread could not take it (at the APC level, say, a
            // short lock's holder lowering since) delivers before the wait blocks: the delivery
            // clears the flag, so a gated one does not hold the wait off twice.
            if wait_level == crate::interrupt::irql::PASSIVE && record.kernel_apc_pending {
                return WaitDisposition::Complete(STATUS_KERNEL_APC);
            }
            start(dispatcher, thread, stamp, replay)
        },
        park_and_switch,
        // The wait-exit delivery: a kernel APC queued while this thread was parked — or armed by
        // the delivery that broke the wait — runs now, before the parked caller reads its wait
        // status. This is where a thread woken mid-wait runs the APC that woke it. The status the
        // wake left is the caller's: a delivered routine's own wait (the suspend APC parks) must
        // not overwrite it.
        || preserving_wait_status(crate::sched::apc::deliver_pending_apcs),
    );
    drop(masked);
    status
}

/// The block path's switch away, and back. The calling thread has just parked on a wait, in this
/// same dispatch-level window: select the next thread and switch to it — the caller's frames stay
/// on its own kernel stack, and the switch resumes them when a wake re-selects the thread. The
/// wake's completion status is the thread's wait-status field.
#[cfg(target_arch = "x86")]
pub fn park_and_switch(dispatch: &mut At<Dispatch>) {
    let mut dispatcher = crate::sched::DISPATCHER.get(dispatch);
    let parked = dispatcher
        .current()
        .expect("a parked thread is the running one");
    let selected = dispatcher
        .select_next()
        .expect("selection always yields the idle fallback");
    crate::sched::switch::switch_to(dispatcher, parked, selected);
}

/// Run `deliver` on the running thread's timeline with its wait status preserved: whatever waits
/// the delivery itself performs, the thread's status afterwards is the one its last wake left — the
/// completion its parked caller is about to read. `deliver` runs below the dispatch level, with no
/// dispatcher borrow live.
pub(crate) fn preserving_wait_status(deliver: impl FnOnce()) {
    let thread = crate::sched::current_thread();
    let status = crate::level::raised::<Dispatch, _>(|dispatch| {
        crate::sched::DISPATCHER
            .get(dispatch)
            .thread(thread)
            .wait_status
    });
    deliver();
    // The same thread, by its id: other threads may have run inside the delivery.
    crate::level::raised::<Dispatch, _>(|dispatch| {
        crate::sched::DISPATCHER
            .get(dispatch)
            .thread_mut(thread)
            .wait_status = status
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::event::{EventKind, EVENT_WAKE_INCREMENT};
    use crate::sched::testkit::{dispatcher, process, thread};
    use crate::sched::thread::ThreadState;
    use crate::sched::wait::rig::*;
    use crate::sched::wait::{replay_interval, replay_timeout, WaitMode, WaitReason};
    use crate::status::{STATUS_SUCCESS, STATUS_TIMEOUT};

    /// E1: a wait broken for a kernel APC replays with the deadline preserved — the replay
    /// re-plants from the due the first attempt recorded, not a fresh now-plus-interval, and the
    /// eventual timeout completes against the original deadline.
    #[test]
    fn a_kernel_apc_broken_wait_replays_without_slipping_the_deadline() {
        let d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, false);

        // The fake clock: the first attempt at 10_000, the replay at 10_500 (the APC's delivery
        // ran in between), the wake after the due.
        let stamps = [stamp(10_000, 5), stamp(10_500, 6), stamp(11_500, 7)];
        let mut step = 0;
        let mut parks = 0;
        let status = wait_with_replay(
            |_| {
                let s = stamps[step];
                step += 1;
                s
            },
            |d, t, stamp, replay| {
                let timeout =
                    replay_timeout(d.thread(t), replay, Some(1_000), stamp.interrupt_time);
                d.wait_single(
                    t,
                    ev,
                    WaitReason::Executive,
                    WaitMode::User,
                    false,
                    timeout,
                    stamp,
                )
            },
            |dispatch| {
                let d = &mut *crate::sched::DISPATCHER.get(dispatch);
                parks += 1;
                // The hand-driven wake: the first park breaks for a kernel APC; the second is the
                // timer's expiry (the model of whatever would wake the thread).
                let current = d.current().expect("the parked thread");
                if parks == 1 {
                    d.unwait(current, STATUS_KERNEL_APC, 0);
                } else {
                    d.expire_timer(d.thread(current).timer.id());
                }
                // The dispatcher re-runs the woken thread (the host driver of the switch).
                let selected = d.select_next().expect("a thread is selected");
                d.enter(selected);
                d.thread_mut(selected).state = ThreadState::Running;
            },
            || {},
        );
        assert_eq!(parks, 2, "the wait parked, replayed, and completed");
        assert_eq!(status, STATUS_TIMEOUT);
        assert_eq!(t.timer.due_time(), 11_000, "the deadline never slipped");
    }

    /// E1b: a routine delivered at the wait exit may wait itself (the suspend APC parks), which
    /// resets the thread's status field; the status the wake left survives the delivery — a
    /// kernel-APC break, or a timeout that completed before the thread ran again.
    #[test]
    fn a_delivered_routines_wait_keeps_the_woken_status() {
        for woken in [STATUS_KERNEL_APC, STATUS_TIMEOUT] {
            let mut d = dispatcher();
            let p = process(8);
            let t = thread(p);
            run(d, t);
            let ev = event(EventKind::Notification, false);
            block_on(d, t, ev, Some(1_000_000));
            if woken == STATUS_KERNEL_APC {
                d.unwait(t, STATUS_KERNEL_APC, 0);
            } else {
                d.expire_timer(t.timer.id());
            }
            run(d, t);

            let inner = event(EventKind::Notification, true);
            preserving_wait_status(|| {
                let mut d = crate::sched::testkit::installed();
                let t = d.current().expect("the running thread");
                let nested = d.wait_single(
                    t,
                    inner,
                    WaitReason::Suspension,
                    WaitMode::Kernel,
                    false,
                    None,
                    stamp(20_000, 9),
                );
                assert_eq!(nested, complete(STATUS_SUCCESS));
                assert_eq!(
                    d.thread(t).wait_status(),
                    STATUS_SUCCESS,
                    "the nested wait reset the field"
                );
            });
            assert_eq!(t.wait_status(), woken);
        }
    } // jscpd:ignore-start: the replay tests below spell out E1's set-up, by design

    /// E1c: the replay loop over a wait whose kernel-APC delivery waits inside the park: the break
    /// still reads as a break, so the wait replays and completes on its own terms (here, its
    /// original deadline) — never as a spurious success.
    #[test]
    fn a_wait_broken_by_a_waiting_delivery_still_replays() {
        let d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, false);
        let inner = event(EventKind::Notification, true);

        let stamps = [stamp(10_000, 5), stamp(10_500, 6)];
        let mut step = 0;
        let mut parks = 0;
        let status = wait_with_replay(
            |_| {
                let s = stamps[step];
                step += 1;
                s
            },
            |d, t, stamp, replay| {
                let timeout =
                    replay_timeout(d.thread(t), replay, Some(1_000), stamp.interrupt_time);
                d.wait_single(
                    t,
                    ev,
                    WaitReason::Executive,
                    WaitMode::User,
                    false,
                    timeout,
                    stamp,
                )
            },
            |dispatch| {
                let d = &mut *crate::sched::DISPATCHER.get(dispatch);
                parks += 1;
                let current = d.current().expect("the parked thread");
                if parks == 1 {
                    d.unwait(current, STATUS_KERNEL_APC, 0);
                } else {
                    d.expire_timer(d.thread(current).timer.id());
                }
                let selected = d.select_next().expect("a thread is selected");
                d.enter(selected);
                d.thread_mut(selected).state = ThreadState::Running;
            },
            // The park's resume tail: the delivered routine waits on its own object.
            || {
                preserving_wait_status(|| {
                    let mut d = crate::sched::testkit::installed();
                    let t = d.current().expect("the running thread");
                    let _ = d.wait_single(
                        t,
                        inner,
                        WaitReason::Suspension,
                        WaitMode::Kernel,
                        false,
                        None,
                        stamp(10_400, 6),
                    );
                });
            },
        );
        assert_eq!(parks, 2, "the break replayed instead of completing");
        assert_eq!(status, STATUS_TIMEOUT);
    }

    /// E2: the replay re-tests satisfaction — a wake that raced the delivery completes the wait
    /// at once instead of re-parking.
    #[test]
    fn the_replay_re_tests_satisfaction() {
        let d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Synchronization, false);
        let waitable = ev;

        let status = wait_with_replay(
            |_| stamp(10_000, 5),
            |d, t, stamp, replay| {
                let timeout =
                    replay_timeout(d.thread(t), replay, Some(1_000), stamp.interrupt_time);
                d.wait_single(
                    t,
                    waitable,
                    WaitReason::Executive,
                    WaitMode::User,
                    false,
                    timeout,
                    stamp,
                )
            },
            |dispatch| {
                let d = &mut *crate::sched::DISPATCHER.get(dispatch);
                // The park breaks for a kernel APC, and the event signals before the replay.
                let current = d.current().expect("the parked thread");
                d.unwait(current, STATUS_KERNEL_APC, 0);
                // The signal raced the delivery: set it, so the replay's satisfaction test finds
                // it and the wait completes at once.
                d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
                let selected = d.select_next().expect("a thread is selected");
                d.enter(selected);
                d.thread_mut(selected).state = ThreadState::Running;
            },
            || {},
        );
        assert_eq!(status, STATUS_SUCCESS, "the replay found the signal");
        assert_eq!(ev.waitable.signal_state(), 0, "the take consumed it");
    }

    /// E3: a deadline that passed during the delivery completes as a timeout — the replay's insert
    /// refuses the past due and never parks.
    #[test]
    fn a_deadline_passed_during_delivery_completes_as_timeout() {
        let d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, false);

        // The clock advances past the due (11_000) during the delivery.
        let stamps = [stamp(10_000, 5), stamp(11_500, 6)];
        let mut step = 0;
        let mut parks = 0;
        let status = wait_with_replay(
            |_| {
                let s = stamps[step];
                step += 1;
                s
            },
            |d, t, stamp, replay| {
                let timeout =
                    replay_timeout(d.thread(t), replay, Some(1_000), stamp.interrupt_time);
                d.wait_single(
                    t,
                    ev,
                    WaitReason::Executive,
                    WaitMode::User,
                    false,
                    timeout,
                    stamp,
                )
            },
            |dispatch| {
                let d = &mut *crate::sched::DISPATCHER.get(dispatch);
                parks += 1;
                let current = d.current().expect("the parked thread");
                d.unwait(current, STATUS_KERNEL_APC, 0);
                let selected = d.select_next().expect("a thread is selected");
                d.enter(selected);
                d.thread_mut(selected).state = ThreadState::Running;
            },
            || {},
        );
        assert_eq!(parks, 1, "the replay never parked");
        assert_eq!(status, STATUS_TIMEOUT);
    }

    /// E4: the delay's replay keeps its shape — a sleep broken by a kernel APC re-parks on its own
    /// timer with the original due, and the caller sees the sleep succeed on the expiry.
    #[test]
    fn the_delay_replay_keeps_its_shape() {
        let d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);

        let stamps = [stamp(10_000, 5), stamp(10_500, 6), stamp(11_500, 7)];
        let mut step = 0;
        let mut parks = 0;
        let status = wait_with_replay(
            |_| {
                let s = stamps[step];
                step += 1;
                s
            },
            |d, t, stamp, replay| {
                let interval = if replay {
                    replay_interval(d.thread(t).timer.due_time, stamp.interrupt_time)
                } else {
                    1_000
                };
                d.delay(t, WaitMode::User, false, interval, stamp)
            },
            |dispatch| {
                let d = &mut *crate::sched::DISPATCHER.get(dispatch);
                parks += 1;
                let current = d.current().expect("the parked thread");
                if parks == 1 {
                    d.unwait(current, STATUS_KERNEL_APC, 0);
                } else {
                    d.expire_timer(d.thread(current).timer.id());
                }
                let selected = d.select_next().expect("a thread is selected");
                d.enter(selected);
                d.thread_mut(selected).state = ThreadState::Running;
            },
            || {},
        );
        assert_eq!(parks, 2);
        assert_eq!(
            Dispatcher::delay_completed(status),
            STATUS_SUCCESS,
            "a timed-out sleep is a successful sleep"
        );
        assert_eq!(t.timer.due_time(), 11_000, "the wake time never slipped");
    }

    /// E5: the alertable and mode fields pass through the replay unchanged — the user-APC and
    /// alert breaks are recorded seams (the runtime layer's delivery); the wait records keep the
    /// fields for that day.
    #[test]
    fn the_replay_passes_the_alertability_and_mode_through() {
        let d = dispatcher();
        let p = process(8);
        let t = thread(p);
        run(d, t);
        let ev = event(EventKind::Notification, false);
        let waitable = ev;

        let stamps = [stamp(10_000, 5), stamp(10_500, 6)];
        let mut step = 0;
        let mut parks = 0;
        let status = wait_with_replay(
            |_| {
                let s = stamps[step];
                step += 1;
                s
            },
            |d, t, stamp, replay| {
                let timeout =
                    replay_timeout(d.thread(t), replay, Some(1_000), stamp.interrupt_time);
                d.wait_single(
                    t,
                    waitable,
                    WaitReason::UserRequest,
                    WaitMode::User,
                    true,
                    timeout,
                    stamp,
                )
            },
            |dispatch| {
                let d = &mut *crate::sched::DISPATCHER.get(dispatch);
                parks += 1;
                let current = d.current().expect("the parked thread");
                if parks == 1 {
                    // The replay's park carries the same fields the first one planted.
                    assert_eq!(d.thread(current).wait_mode(), WaitMode::User);
                    assert!(d.thread(current).wait_alertable());
                    d.unwait(current, STATUS_KERNEL_APC, 0);
                } else {
                    // The second park (the replay's) is observed with its fields intact, then
                    // completed by the signal.
                    assert_eq!(d.thread(current).wait_mode(), WaitMode::User);
                    assert!(d.thread(current).wait_alertable());
                    d.set_event(ev.id(), EVENT_WAKE_INCREMENT);
                }
                let selected = d.select_next().expect("a thread is selected");
                d.enter(selected);
                d.thread_mut(selected).state = ThreadState::Running;
            },
            || {},
        );
        assert_eq!(parks, 2, "one break, one replay, one completion");
        assert_eq!(status, STATUS_SUCCESS);
        assert_eq!(t.wait_mode(), WaitMode::User, "the mode passed through");
        assert!(t.wait_alertable(), "the alertability passed through");
    } // jscpd:ignore-end
}
