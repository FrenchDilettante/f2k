//! The event object: the smallest waitable kernel object.
//!
//! An event is its waitable header plus nothing else — the smallest waitable kernel object. Two
//! flavors share every path: a notification (manual-reset) event signals until cleared and one
//! signal wakes every waiter, a synchronization (auto-reset) event's signal serves exactly one
//! waiter. Which flavor an event is decides only what a satisfied wait does to the signal — the
//! wait discipline is one code.
//!
//! An event object is a record of the dispatcher database; a kernel structure that synchronizes
//! on an event of its own (a lock, a file object, a device) embeds one, as Windows 2000 embeds a
//! KEVENT, and names it by its address once it is in place ([`Event::init`]).

use super::dispatcher::Dispatcher;
use super::list;
use super::wait::{WaitKind, Waitable, WaitableId, Waiters};

/// The priority increment a set grants the waiters it wakes.
pub const EVENT_WAKE_INCREMENT: i8 = 1;

/// The two event flavors.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EventKind {
    /// Manual-reset: signaled until cleared; one signal wakes every waiter present.
    Notification,
    /// Auto-reset: one signal wakes exactly one waiter, and the satisfy consumes the signal.
    Synchronization,
}

impl EventKind {
    /// The flavor's waitable kind.
    const fn wait_kind(self) -> WaitKind {
        match self {
            EventKind::Notification => WaitKind::NotificationEvent,
            EventKind::Synchronization => WaitKind::SynchronizationEvent,
        }
    }
}

/// An event: a waitable object with no state beyond its header.
pub struct Event {
    /// The waitable header — the whole object.
    pub(crate) waitable: Waitable,
}

impl Event {
    /// A fresh event to embed, of `kind` with the given initial signal state. Call [`Event::init`]
    /// once the event is at its final address.
    pub const fn new(kind: EventKind, signaled: bool) -> Self {
        Event {
            waitable: Waitable::new(kind.wait_kind(), signaled as i32),
        }
    }

    /// A fresh event object: the record `index` of the event pool.
    pub const fn record(index: u16, kind: EventKind, signaled: bool) -> Self {
        Event {
            waitable: Waitable::with_id(
                kind.wait_kind(),
                signaled as i32,
                WaitableId::Event(index),
            ),
        }
    }

    /// Name an embedded event by its address; call once at its final address, before anything
    /// waits on it.
    pub fn init(&self) {
        self.waitable.init();
    }

    /// The event's flavor.
    pub fn kind(&self) -> EventKind {
        match self.waitable.kind() {
            WaitKind::SynchronizationEvent => EventKind::Synchronization,
            _ => EventKind::Notification,
        }
    }

    /// The signal state: positive means signaled.
    pub fn signal_state(&self) -> i32 {
        self.waitable.signal_state()
    }

    /// Whether the event is signaled.
    pub fn signaled(&self) -> bool {
        self.waitable.signal_state() > 0
    }

    /// Clear the event: the write-only fast form. Clearing wakes nobody — a waiter parked on the
    /// event stays parked until a later signal or its own timeout.
    pub fn clear(&self) {
        self.waitable.set_signal_state(0);
    }

    /// Reset the event, returning its previous signal state.
    pub fn reset(&self) -> i32 {
        let previous = self.waitable.signal_state();
        self.waitable.set_signal_state(0);
        previous
    }

    /// The event's name, as the dispatcher's entries take it ([`Dispatcher::set_event`]): a pool
    /// record's index, or an embedded event's address.
    pub fn id(&self) -> WaitableId {
        self.waitable.id()
    }
}

impl From<&Event> for WaitableId {
    /// The event's name ([`Event::id`]).
    fn from(event: &Event) -> Self {
        event.id()
    }
}

impl Dispatcher {
    /// Reset the event `event`, returning its previous signal state. Resetting wakes nobody.
    pub fn reset_event(&mut self, event: WaitableId) -> i32 {
        let header = self.header_mut(event);
        core::mem::replace(&mut header.signal_state, 0)
    }

    /// Signal the event `event`, granting its waiters a wake boost of `increment`, and return the
    /// previous signal state.
    ///
    /// With no waiters the signal parks on the event — for both flavors — until a waiter consumes
    /// it. With waiters: a notification event signals and wakes every waiter present; a
    /// synchronization event wakes exactly one, the oldest — and with a single waiter it does so
    /// directly, leaving the signal state unwritten (it stays clear, which a one-waiter walk would
    /// have produced anyway).
    pub fn set_event(&mut self, event: WaitableId, increment: i8) -> i32 {
        let header = self.header_mut(event);
        let previous = header.signal_state;
        let kind = header.kind;
        let Some(head) = list::first(self, Waiters(event)) else {
            self.header_mut(event).signal_state = 1;
            return previous;
        };

        let block = *self.block(head);
        if kind == WaitKind::NotificationEvent || block.wait_all {
            if previous == 0 {
                self.header_mut(event).signal_state = 1;
                self.satisfy_waiters(event, increment);
            }
        } else {
            // The synchronization fast path: exactly one waiter, served directly.
            self.unwait(block.thread, block.key, increment);
        }
        previous
    }
}

/// A system thread's work event (the console control thread's, the raw input thread's): a static
/// synchronization event, set for each piece of work, waited on by its own threads. It is named
/// by its address in the dispatcher database ([`WaitableId::Embedded`]), and reached only through
/// the dispatcher once named.
#[cfg(target_arch = "x86")]
pub struct WorkEvent(core::cell::UnsafeCell<Event>);

// SAFETY: the event is touched directly once, by `init` at boot: before its thread exists,
// before anything sets it, and before any other processor starts (the boot processor starts them
// after the boot, which orders its writes before their first instruction). From then on only the
// dispatcher reaches its header, by its address, under the dispatcher lock (KiDispatcherLock).
#[cfg(target_arch = "x86")]
unsafe impl Sync for WorkEvent {}

#[cfg(target_arch = "x86")]
impl WorkEvent {
    /// A synchronization event, not signaled; [`WorkEvent::init`] names it.
    pub const fn new() -> Self {
        WorkEvent(core::cell::UnsafeCell::new(Event::new(
            EventKind::Synchronization,
            false,
        )))
    }

    /// Name the event by its address: once, at boot, before its thread exists and before any
    /// other processor starts.
    pub fn init(&'static self) {
        let _masked = crate::pcr::pcr().mask_guard();
        // SAFETY: the one direct reach into the event (see the `Sync` impl): nothing on any
        // processor waits on it or sets it yet, and interrupts are masked for the reference's life.
        unsafe { (*self.0.get()).init() };
    }

    /// The event's name: its header's address. No reference to the event is formed.
    pub fn id(&self) -> WaitableId {
        // SAFETY: a projection inside the static's own cell: it computes the header's address and
        // reads nothing.
        let header = unsafe { core::ptr::addr_of_mut!((*self.0.get()).waitable) };
        WaitableId::Embedded(core::ptr::NonNull::new(header).expect("a static is not null"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sched::testkit::dispatcher;
    use crate::sched::wait::{WaitKind, WAIT_KIND_MASK};

    fn event(kind: EventKind, signaled: bool) -> &'static Event {
        let ev = Box::leak(Box::new(Event::new(kind, signaled)));
        ev.init();
        ev
    }

    /// Initialization, both flavors, both initial states: the flavor lands on the kind, the initial
    /// state on the signal, the waiters list starts closed and empty — and an event created
    /// signaled stays signaled until something consumes it; no flavor resets at creation.
    #[test]
    fn events_initialize_both_flavors() {
        let notification = event(EventKind::Notification, false);
        assert_eq!(notification.kind(), EventKind::Notification);
        assert_eq!(notification.signal_state(), 0);
        assert!(notification.waitable.waiters().is_empty());

        let synchronization = event(EventKind::Synchronization, false);
        assert_eq!(synchronization.kind(), EventKind::Synchronization);
        assert_eq!(synchronization.signal_state(), 0);

        let signaled_notification = event(EventKind::Notification, true);
        let signaled_synchronization = event(EventKind::Synchronization, true);
        assert_eq!(signaled_notification.signal_state(), 1);
        assert_eq!(signaled_synchronization.signal_state(), 1);
        assert!(signaled_notification.signaled());
        assert!(signaled_synchronization.signaled());
    }

    /// Read, clear, reset: read reports the current state, clear is the write-only fast form, reset
    /// returns the previous state. None of the three touches the waiters — clearing an event wakes
    /// nobody.
    #[test]
    fn read_clear_reset_report_the_state() {
        let mut d = dispatcher();
        let ev = event(EventKind::Notification, true);

        assert_eq!(ev.signal_state(), 1);
        ev.clear();
        assert_eq!(ev.signal_state(), 0);
        assert_eq!(
            d.set_event(ev.id(), EVENT_WAKE_INCREMENT),
            0,
            "set returns the previous state"
        );
        assert_eq!(ev.reset(), 1, "reset returns the previous state");
        assert_eq!(ev.signal_state(), 0);
        assert_eq!(
            ev.reset(),
            0,
            "a second reset reports the already-clear state"
        );
        assert!(ev.waitable.waiters().is_empty());
    }

    /// A set with no waiters parks the signal on the event, for both flavors: the reset happens at
    /// a satisfied wait (the auto-reset take), never at the set.
    #[test]
    fn a_set_with_no_waiters_parks_the_signal() {
        let mut d = dispatcher();
        let notification = event(EventKind::Notification, false);
        let synchronization = event(EventKind::Synchronization, false);

        assert_eq!(d.set_event(notification.id(), EVENT_WAKE_INCREMENT), 0);
        assert_eq!(d.set_event(synchronization.id(), EVENT_WAKE_INCREMENT), 0);
        assert_eq!(notification.signal_state(), 1);
        assert_eq!(
            synchronization.signal_state(),
            1,
            "an auto-reset event with no waiters holds its signal"
        );
    }

    /// The kind ordinals: the events, the thread object, the timer flavors, and the mask that folds
    /// the timer kinds onto the event rule — stable kernel data the satisfy dispatch reads.
    #[test]
    fn the_kind_ordinals_and_mask() {
        assert_eq!(WaitKind::NotificationEvent as u8, 0);
        assert_eq!(WaitKind::SynchronizationEvent as u8, 1);
        assert_eq!(WaitKind::Thread as u8, 6);
        assert_eq!(WaitKind::TimerNotification as u8, 8);
        assert_eq!(WaitKind::TimerSynchronization as u8, 9);
        assert_eq!(WAIT_KIND_MASK, 0x7);

        // The masked rule: the timer kinds sit on the event rule.
        assert!(!WaitKind::NotificationEvent.consumes_signal());
        assert!(WaitKind::SynchronizationEvent.consumes_signal());
        assert!(!WaitKind::Thread.consumes_signal());
        assert!(!WaitKind::TimerNotification.consumes_signal());
        assert!(WaitKind::TimerSynchronization.consumes_signal());
    }
}
