//! Interrupt objects (KINTERRUPT): a service, the vector and level it is claimed at, and the
//! object's spin lock (KINTERRUPT's ActualLock).
//!
//! # The interrupt spin lock
//!
//! Windows 2000's KiInterruptDispatch runs a service holding its object's lock: the claim raised
//! the processor to the object's level (to its synchronize level, where that is higher), and the
//! lock is taken at that level before the service is called and freed after it, before the
//! interrupt's end lowers. KeSynchronizeExecution is the same lock from the other side: raise to
//! the synchronize level, take the lock, run the caller's routine, free, lower. The raise keeps the
//! service out on the caller's own processor; the lock keeps it out on every other processor (an
//! interrupt delivered to another processor, once the I/O APIC routes lines to more than one), and
//! keeps two synchronizers out of each other.
//!
//! The lock is a [`SpinLock`]. Uncontended (the raise already excludes every holder on the
//! service's own processor), the service pays its exchange and its release store. A service that
//! panics leaves the lock held: the stop that follows freezes the machine, so nothing takes it
//! again.

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use crate::interrupt::irql::{Irql, OldIrql};
use crate::level::{At, Clock, Ide, Keyboard, Level, Mouse};
use crate::sync::spin::SpinLock;

/// An interrupt service that takes no level token: `(object, service_context)`. The return value
/// reports the interrupt handled; a shared vector runs every object's service regardless. The
/// kernel's own interrupts are all typed; the host tests' objects, at levels of their own, use
/// this.
pub type InterruptService = fn(&InterruptObject, usize) -> bool;

/// An interrupt service at level `L`, handed that level's token: `(at, service_context)`.
pub type TypedService<L> = fn(&mut At<L>, usize) -> bool;

/// An interrupt service at the clock level.
pub type ClockService = TypedService<Clock>;

/// An interrupt service at the keyboard's level.
pub type KeyboardService = TypedService<Keyboard>;

/// An interrupt service at the IDE disk's level.
pub type IdeService = TypedService<Ide>;

/// An interrupt service at the PS/2 mouse's level.
pub type MouseService = TypedService<Mouse>;

/// What an object's claim runs. A service that takes a level token is typed by its level, so the
/// token it is handed is the one the claim raised to.
#[derive(Clone, Copy)]
pub(super) enum Service {
    /// A service that takes no token.
    Untyped(InterruptService),
    /// A clock-level service.
    Clock(ClockService),
    /// A keyboard-level service.
    Keyboard(KeyboardService),
    /// An IDE-level service.
    Ide(IdeService),
    /// A mouse-level service.
    Mouse(MouseService),
}

impl Service {
    /// A typed service's level, from the level table; none for an untyped one.
    #[inline]
    fn level(self) -> Option<Irql> {
        match self {
            Service::Untyped(_) => None,
            Service::Clock(_) => Some(Clock::irql()),
            Service::Keyboard(_) => Some(Keyboard::irql()),
            Service::Ide(_) => Some(Ide::irql()),
            Service::Mouse(_) => Some(Mouse::irql()),
        }
    }
}

/// One connected (or connectable) interrupt.
pub struct InterruptObject {
    pub(super) service: Service,
    pub(super) service_context: usize,
    /// The vector the object is connected at: the one it was built with, or the one the HAL's
    /// vector query handed its line ([`InterruptObject::set_vector`]) before it was connected.
    vector: AtomicU8,
    /// An untyped object's level; a typed object's is its level type's, read from the level
    /// table at use ([`InterruptObject::level`]).
    pub(super) level: Irql,
    /// An untyped object's synchronize level; a typed object's is its level's.
    pub(super) synchronize_level: Irql,
    pub(super) shareable: bool,
    pub(super) level_triggered: bool,
    /// Set and cleared by connect and disconnect, raised to the synchronize level.
    pub(super) connected: AtomicBool,
    /// The object's spin lock (KINTERRUPT's ActualLock): held by the service while it runs and by
    /// [`InterruptObject::synchronize`]'s routine, each at the synchronize level.
    pub(super) lock: SpinLock,
}

impl InterruptObject {
    /// A zeroed object; call [`initialize`] before use.
    #[cfg_attr(not(test), allow(dead_code))]
    pub const fn zeroed() -> Self {
        Self {
            service: Service::Untyped(never_service),
            service_context: 0,
            vector: AtomicU8::new(0),
            level: Irql(0),
            synchronize_level: Irql(0),
            shareable: false,
            level_triggered: false,
            connected: AtomicBool::new(false),
            lock: SpinLock::new(),
        }
    }

    /// An object whose service runs at the clock level and is handed its token: the service and
    /// its context, the vector, and the sharing mode. The level and the synchronize level are the
    /// clock's. The object starts disconnected; validity is checked at connect.
    pub const fn at_clock(
        service: ClockService,
        service_context: usize,
        vector: u8,
        level_triggered: bool,
        shareable: bool,
    ) -> Self {
        Self::typed::<Clock>(
            Service::Clock(service),
            service_context,
            vector,
            level_triggered,
            shareable,
        )
    }

    /// An object whose service runs at the keyboard's level and is handed its token (see
    /// [`InterruptObject::at_clock`]).
    pub const fn at_keyboard(
        service: KeyboardService,
        service_context: usize,
        vector: u8,
        level_triggered: bool,
        shareable: bool,
    ) -> Self {
        Self::typed::<Keyboard>(
            Service::Keyboard(service),
            service_context,
            vector,
            level_triggered,
            shareable,
        )
    }

    /// An object whose service runs at the PS/2 mouse's level and is handed its token (see
    /// [`InterruptObject::at_clock`]).
    pub const fn at_mouse(
        service: MouseService,
        service_context: usize,
        vector: u8,
        level_triggered: bool,
        shareable: bool,
    ) -> Self {
        Self::typed::<Mouse>(
            Service::Mouse(service),
            service_context,
            vector,
            level_triggered,
            shareable,
        )
    }

    /// An object whose service runs at the IDE disk's level and is handed its token (see
    /// [`InterruptObject::at_clock`]).
    pub const fn at_ide(
        service: IdeService,
        service_context: usize,
        vector: u8,
        level_triggered: bool,
        shareable: bool,
    ) -> Self {
        Self::typed::<Ide>(
            Service::Ide(service),
            service_context,
            vector,
            level_triggered,
            shareable,
        )
    }

    /// An object served at level `L`, which is both its level and its synchronize level: read
    /// from the level table when the object is connected and claimed, since the HAL installs the
    /// device levels at boot, after these statics are built.
    const fn typed<L: Level>(
        service: Service,
        service_context: usize,
        vector: u8,
        level_triggered: bool,
        shareable: bool,
    ) -> Self {
        Self {
            service,
            service_context,
            vector: AtomicU8::new(vector),
            level: Irql(0),
            synchronize_level: Irql(0),
            shareable,
            level_triggered,
            connected: AtomicBool::new(false),
            lock: SpinLock::new(),
        }
    }

    /// The level the object's service runs at: a typed object's level type's, an untyped one's
    /// own.
    #[inline]
    pub(super) fn level(&self) -> Irql {
        self.service.level().unwrap_or(self.level)
    }

    /// The level the object's lock is taken at: a typed object's level type's, an untyped one's
    /// own.
    #[inline]
    pub(super) fn synchronize_level(&self) -> Irql {
        self.service.level().unwrap_or(self.synchronize_level)
    }

    /// An object whose service takes no level token, at its own `level` (also its synchronize
    /// level): a HAL's own interrupt at a level no level type names (the local APIC's error
    /// interrupt, at IPI_LEVEL). The object starts disconnected; validity is checked at connect.
    pub const fn at_level(
        service: InterruptService,
        service_context: usize,
        vector: u8,
        level: Irql,
        level_triggered: bool,
        shareable: bool,
    ) -> Self {
        Self {
            service: Service::Untyped(service),
            service_context,
            vector: AtomicU8::new(vector),
            level,
            synchronize_level: level,
            shareable,
            level_triggered,
            connected: AtomicBool::new(false),
            lock: SpinLock::new(),
        }
    }

    /// The vector this object is bound to.
    pub fn vector(&self) -> u8 {
        // Written only before the object is connected (`set_vector`), by the code that connects
        // it; the connect's own ordering publishes it to every other reader.
        self.vector.load(Ordering::Relaxed)
    }

    /// Bind the object to `vector`, the one the HAL's vector query handed its line
    /// (HalGetInterruptVector's answer, which a Windows driver passes to KeInitializeInterrupt):
    /// the personality decides a device line's vector at boot, after the object was built.
    ///
    /// # Panics
    ///
    /// The object is connected: a connected object's vector names its slot in the vector table.
    pub fn set_vector(&self, vector: u8) {
        assert!(
            !self.is_connected(),
            "a connected interrupt object's vector changed"
        );
        self.vector.store(vector, Ordering::Relaxed);
    }

    /// Whether this object is connected.
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    /// Run the service under the object's lock (KiInterruptDispatch's take of ActualLock), once the
    /// claim has raised the processor from `previous` to `claimed`, the level of the vector's first
    /// object. An object whose synchronize level is above the claim's is raised to it for the
    /// service, as Windows 2000 raises to SynchronizeIrql when it differs from the object's level.
    pub(super) fn serve(&self, previous: OldIrql, claimed: Irql) {
        let synchronize_level = self.synchronize_level();
        if synchronize_level > claimed {
            let raised = self.lock.acquire_raised_raw(synchronize_level);
            self.call(previous, claimed);
            // SAFETY: the take just above holds the lock on this processor, its raise returned
            // `raised`, and the service, which ran under it, has returned.
            unsafe { self.lock.release_raw(raised) };
        } else {
            // The claim's raise is the synchronize level's (at or above the dispatch level): the
            // take alone.
            self.lock.acquire_at_dpc_level_raw();
            self.call(previous, claimed);
            // SAFETY: the take just above holds the lock on this processor, and the service, which
            // ran under it, has returned.
            unsafe { self.lock.release_from_dpc_level_raw() };
        }
    }

    /// KeSynchronizeExecution: run `routine` with the object's service excluded, raised to the
    /// synchronize level and holding the object's lock, then free it and lower back. Returns the
    /// routine's result. The raise keeps the service out on this processor; the lock keeps it out
    /// on the others, and other synchronizers out everywhere.
    pub fn synchronize(&self, routine: fn(usize) -> bool, context: usize) -> bool {
        let previous = self.lock.acquire_raised_raw(self.synchronize_level());
        let result = routine(context);
        // SAFETY: the take above holds the lock on this processor, its raise returned `previous`,
        // and the routine, which ran under it, has returned.
        unsafe { self.lock.release_raw(previous) };
        result
    }

    /// Call the service: a typed one is handed its level's token.
    fn call(&self, previous: OldIrql, claimed: Irql) {
        match self.service {
            Service::Untyped(service) => {
                service(self, self.service_context);
            }
            Service::Clock(service) => serve_at(service, self.service_context, previous, claimed),
            Service::Keyboard(service) => {
                serve_at(service, self.service_context, previous, claimed)
            }
            Service::Ide(service) => serve_at(service, self.service_context, previous, claimed),
            Service::Mouse(service) => serve_at(service, self.service_context, previous, claimed),
        }
    }
}

/// Run a service typed by its level `L`, handing it the token the claim proves: the claim raised
/// the processor from `previous` to `claimed`.
fn serve_at<L: Level>(service: TypedService<L>, context: usize, previous: OldIrql, claimed: Irql) {
    // A typed service is handed the token the claim proves, so it must have been claimed at its
    // own level (a shared vector's second object could differ), from below it.
    assert!(
        claimed == L::irql() && previous.level() < claimed,
        "a typed interrupt service claimed at another level"
    );
    // SAFETY: an entry: the claim raised the processor to `L` from below it (both checked just
    // above), so no other token for `L` is live; the token dies with the call, before the claim's
    // end lowers.
    let mut at = unsafe { At::<L>::enter() };
    service(&mut at, context);
}

/// A service that can never be called: the zeroed object's placeholder (a connected object always
/// has a real service).
fn never_service(_object: &InterruptObject, _context: usize) -> bool {
    false
}

/// Fill an interrupt object: the service and its context, the vector and its level, the synchronize
/// level, and the sharing mode. The object starts disconnected. Validity is checked at connect.
// clippy::too_many_arguments: the inputs mirror the interrupt connection's data one for one
// (service and its context, vector, level, synchronize level, triggered, shared), which arrives
// as discrete values at connect; the fn is not yet wired to its caller.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
pub fn initialize(
    object: &mut InterruptObject,
    service: InterruptService,
    service_context: usize,
    vector: u8,
    level: Irql,
    synchronize_level: Irql,
    level_triggered: bool,
    shareable: bool,
) {
    object.service = Service::Untyped(service);
    object.service_context = service_context;
    object.vector = AtomicU8::new(vector);
    object.level = level;
    object.synchronize_level = synchronize_level;
    object.level_triggered = level_triggered;
    object.shareable = shareable;
    object.connected = AtomicBool::new(false);
    object.lock = SpinLock::new();
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::interrupt::irql::{IDE, PASSIVE};
    use crate::interrupt::test_support::{recording_service, SERVICE_CALLS};
    use crate::pcr::pcr;

    thread_local! {
        /// What the probing service saw: the level, and whether this processor held its object's
        /// lock.
        static SEEN: Cell<Option<(Irql, bool)>> = const { Cell::new(None) };
    }

    fn probe(object: &InterruptObject, _context: usize) -> bool {
        SEEN.with(|seen| seen.set(Some((pcr().current(), object.lock.is_held_here()))));
        true
    }

    /// An object at `level` with the given synchronize level, served by the probe.
    fn probed(level: Irql, synchronize_level: Irql) -> InterruptObject {
        let mut object = InterruptObject::zeroed();
        initialize(
            &mut object,
            probe,
            0,
            0x3E,
            level,
            synchronize_level,
            false,
            false,
        );
        object
    }

    /// Serve `object` as the claim does: raised to `claimed`, served, lowered.
    fn serve_claimed(object: &InterruptObject, claimed: Irql) {
        let previous = pcr().raise(claimed);
        object.serve(previous, claimed);
        pcr().lower(previous);
    }

    /// The service runs holding its object's lock (KiInterruptDispatch's ActualLock), at the
    /// claim's level; the lock is free again once it returns.
    #[test]
    fn the_service_runs_holding_the_objects_lock() {
        let object = probed(IDE, IDE);
        serve_claimed(&object, IDE);
        assert_eq!(SEEN.with(Cell::take), Some((IDE, true)));
        assert!(!object.lock.is_held());
        assert_eq!(pcr().current(), PASSIVE);
        assert_eq!(pcr().audit(), Ok(()));
    }

    /// An object whose synchronize level is above its claim's level is served raised to it, and
    /// put back to the claim's level after.
    #[test]
    fn a_higher_synchronize_level_is_raised_to_for_the_service() {
        let object = probed(IDE, Irql(20));
        let previous = pcr().raise(IDE);
        object.serve(previous, IDE);
        assert_eq!(pcr().current(), IDE, "back at the claim's level");
        pcr().lower(previous);
        assert_eq!(SEEN.with(Cell::take), Some((Irql(20), true)));
        assert!(!object.lock.is_held());
    }

    /// A synchronizer on another processor (a host thread) excludes the service: while it holds
    /// the object's lock, the service waits for it, and runs once it is freed.
    #[test]
    fn a_synchronizer_on_another_processor_excludes_the_service() {
        use std::sync::atomic::AtomicU8;
        use std::sync::Barrier;

        static STAGE: AtomicU8 = AtomicU8::new(0);
        static BARRIER: Barrier = Barrier::new(2);
        fn hold(_context: usize) -> bool {
            BARRIER.wait();
            // Give the service time to reach the lock and spin on it.
            std::thread::sleep(std::time::Duration::from_millis(if cfg!(miri) {
                1
            } else {
                20
            }));
            STAGE.store(1, Ordering::SeqCst);
            true
        }
        fn after(_object: &InterruptObject, _context: usize) -> bool {
            assert_eq!(
                STAGE.load(Ordering::SeqCst),
                1,
                "the service ran inside the routine"
            );
            STAGE.store(2, Ordering::SeqCst);
            true
        }
        let object: &'static InterruptObject = Box::leak(Box::new({
            let mut object = InterruptObject::zeroed();
            initialize(&mut object, after, 0, 0x3E, IDE, IDE, false, false);
            object
        }));
        std::thread::scope(|scope| {
            scope.spawn(|| assert!(object.synchronize(hold, 0)));
            BARRIER.wait();
            serve_claimed(object, IDE);
        });
        assert_eq!(STAGE.load(Ordering::SeqCst), 2);
    }

    /// Initialize fills every field and connects nothing: the service and context round-trip, the
    /// levels round-trip, sharing and mode round-trip, and the object starts disconnected with a
    /// free lock.
    #[test]
    fn initialize_fills_everything_and_connects_nothing() {
        let mut object = InterruptObject::zeroed();
        initialize(
            &mut object,
            recording_service,
            0xABCD,
            0x35,
            Irql(5),
            Irql(6),
            true,
            true,
        );
        assert_eq!(object.vector(), 0x35);
        assert_eq!(object.service_context, 0xABCD);
        assert_eq!(object.level, Irql(5));
        assert_eq!(object.synchronize_level, Irql(6));
        assert!(object.level_triggered);
        assert!(object.shareable);
        assert!(!object.is_connected());
        assert!(!object.lock.is_held());
        // The service is the one that was installed, untyped (it takes no level token): called,
        // it is the recorder that logs, with the object's context.
        let Service::Untyped(service) = object.service else {
            panic!("the service is installed untyped");
        };
        SERVICE_CALLS.with(|calls| calls.borrow_mut().clear());
        assert!(service(&object, object.service_context));
        assert_eq!(SERVICE_CALLS.with(|calls| calls.borrow().clone()), [0xABCD]);
    }
}
