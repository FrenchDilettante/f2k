// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The vector table: the hardware band's vectors, each unconnected, connected to one interrupt
//! object, or chained to two, and the connect/disconnect discipline that keeps an unconnected line
//! masked.
//!
//! The band is every vector either HAL personality delivers through the interrupt core: 0x30 to
//! 0xFF. The standard PC (hal.dll, the 8259 pair) uses its first sixteen, line `n` at 0x30 + `n`
//! ([`crate::hal::FIRST_VECTOR`]); the MP HAL (halmps/halmacpi, the APIC) spreads its vectors over
//! the whole band, the APIC ranking each by its priority class, `vector >> 4` (classes 3 to 15).
//! Below the band sit the exceptions, the system services' gates (0x2A-0x2E) and the APIC's
//! spurious vector, 0x1F, which never reaches the core ([`super::reserved`]). Which vectors a
//! personality can enable is its controller's to say: connecting to one it does not deliver fails
//! at the enable.

use core::sync::atomic::{AtomicPtr, Ordering};

use super::{Controller, InterruptObject};
use crate::interrupt::irql::{HIGH, SYNCH};
use crate::pcr::pcr;

/// First hardware vector: the bottom of the band, the standard PC's line 0 and the APIC's
/// priority class 3.
pub const FIRST_VECTOR: u8 = 0x30;

/// Last hardware vector: the top of the APIC's priority class 15.
pub const LAST_VECTOR: u8 = 0xFF;

/// How many hardware vectors the band holds.
pub const VECTOR_COUNT: usize = (LAST_VECTOR - FIRST_VECTOR) as usize + 1;

// The standard PC's sixteen lines are the band's first (the band runs to the top vector, so it
// holds the last of them too).
const _: () = assert!(crate::hal::FIRST_VECTOR == FIRST_VECTOR);

/// The vectors the IDT fills with interrupt stubs, in order. One source of truth for the generated
/// stubs, the table, and the tests.
pub const IRQ_VECTORS: [u8; VECTOR_COUNT] = {
    let mut vectors = [0; VECTOR_COUNT];
    let mut index = 0;
    while index < VECTOR_COUNT {
        vectors[index] = FIRST_VECTOR + index as u8;
        index += 1;
    }
    vectors
};

/// What occupies a vector: nothing, one object, or a shared pair.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VectorState {
    /// No object; the line is (must be) masked.
    Unconnected,
    /// One object, normal dispatch.
    Connected,
    /// Two objects sharing; served in order.
    Chained,
    /// A state the connect discipline can never produce.
    Unknown,
}

/// The vector table: the band's slots and their objects.
///
/// The slots are atomics, so the table is a plain static: the interrupt dispatch reads them with
/// no lock, and connect and disconnect change them raised to the synchronize level (interrupts
/// masked), so no claim on this processor reads a slot halfway through a change; a claim on
/// another reads whole pointers to static objects. Connect and disconnect check a slot, then store
/// it: their callers serialize them across processors with the dispatcher lock, as Windows 2000's
/// KeConnectInterrupt and KeDisconnectInterrupt take it (`interrupt::connect` on target;
/// the boot's clock connect runs before any other processor starts).
pub struct VectorTable {
    slots: [Slot; VECTOR_COUNT],
}

struct Slot {
    /// The connected objects, in service order; null for none. A chain is exactly two (a driver
    /// may share its line with one other). Only `&'static` objects are stored:
    /// [`VectorTable::connect`] takes nothing else.
    objects: [AtomicPtr<InterruptObject>; 2],
}

impl Slot {
    /// An unconnected slot.
    const fn empty() -> Slot {
        Slot {
            objects: [
                AtomicPtr::new(core::ptr::null_mut()),
                AtomicPtr::new(core::ptr::null_mut()),
            ],
        }
    }

    /// The object in position `at`, if any.
    fn object(&self, at: usize) -> Option<&'static InterruptObject> {
        let object = self.objects[at].load(Ordering::SeqCst);
        // SAFETY: a slot holds null or an object `connect` stored, which took it as
        // `&'static InterruptObject`: valid and shared for the kernel's lifetime.
        unsafe { object.cast_const().as_ref() }
    }

    /// Store `object` (or none) in position `at`.
    fn store(&self, at: usize, object: Option<&'static InterruptObject>) {
        let pointer = object.map_or(core::ptr::null_mut(), |object| {
            core::ptr::from_ref(object).cast_mut()
        });
        self.objects[at].store(pointer, Ordering::SeqCst);
    }

    /// Whether position `at` holds `object`.
    fn holds(&self, at: usize, object: &InterruptObject) -> bool {
        self.object(at)
            .is_some_and(|held| core::ptr::eq(held, object))
    }
}

impl VectorTable {
    /// An empty table: every slot unconnected.
    pub const fn zeroed() -> Self {
        Self {
            slots: [const { Slot::empty() }; VECTOR_COUNT],
        }
    }

    /// The vector's slot index, or none outside the hardware band.
    fn index_of(vector: u8) -> Option<usize> {
        if !(FIRST_VECTOR..=LAST_VECTOR).contains(&vector) {
            None
        } else {
            Some((vector - FIRST_VECTOR) as usize)
        }
    }

    /// Classify a vector: the four-way state read off the table.
    pub fn classify(&self, vector: u8) -> VectorState {
        match self.connected(vector) {
            _ if Self::index_of(vector).is_none() => VectorState::Unknown,
            [None, None] => VectorState::Unconnected,
            [Some(_), None] => VectorState::Connected,
            [Some(_), Some(_)] => VectorState::Chained,
            [None, Some(_)] => VectorState::Unknown,
        }
    }

    /// Whether an object is connected to the vector: the condition under which its line may be
    /// enabled (an unconnected line stays masked).
    pub fn has_object(&self, vector: u8) -> bool {
        matches!(
            self.classify(vector),
            VectorState::Connected | VectorState::Chained
        )
    }

    /// The objects connected to a vector, in service order.
    pub fn connected(&self, vector: u8) -> [Option<&'static InterruptObject>; 2] {
        let Some(index) = Self::index_of(vector) else {
            return [None, None];
        };
        let slot = &self.slots[index];
        [slot.object(0), slot.object(1)]
    }

    /// Connect `object` to its vector: wire the slot and enable the line. Returns whether it
    /// connected: an already-connected object connects nowhere, an invalid one is refused without
    /// side effects, a failing enable rolls everything back, and a sharable newcomer may join a
    /// compatible incumbent. The object is a static (or leaked): the table keeps it for the
    /// kernel's lifetime.
    pub fn connect(
        &self,
        object: &'static InterruptObject,
        controller: &mut dyn Controller,
    ) -> bool {
        // The validity gate: the level must fit the platform's scale, the synchronize level must
        // not undercut it, and the vector must lie in the hardware band.
        if object.level() > HIGH
            || object.synchronize_level() < object.level()
            || Self::index_of(object.vector()).is_none()
        {
            return false;
        }

        // An already-connected object connects nowhere.
        if object.is_connected() {
            return false;
        }

        // The synchronize level (interrupts masked) for the whole state change.
        let previous = pcr().raise(SYNCH);
        let index = Self::index_of(object.vector()).unwrap();
        let slot = &self.slots[index];
        let mut connected_now = false;

        match slot.object(0) {
            None => {
                // An unconnected vector: wire the slot, then enable the line. A failing enable
                // leaves everything as it was.
                object.connected.store(true, Ordering::SeqCst);
                slot.store(0, Some(object));
                if controller.enable(object.vector()) {
                    connected_now = true;
                } else {
                    slot.store(0, None);
                    object.connected.store(false, Ordering::SeqCst);
                }
            }
            Some(incumbent) => {
                // A connected vector: only a sharable newcomer with the same trigger mode may
                // join, and only into the one free chain slot.
                let compatible = object.shareable
                    && incumbent.shareable
                    && object.level_triggered == incumbent.level_triggered;
                if compatible && slot.object(1).is_none() {
                    object.connected.store(true, Ordering::SeqCst);
                    slot.store(1, Some(object));
                    connected_now = true;
                }
            }
        }

        pcr().lower(previous);
        connected_now
    }

    /// Disconnect `object`: mask the line (unless another object still serves it) and clear the
    /// slot. Returns whether the object had been connected.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn disconnect(&self, object: &InterruptObject, controller: &mut dyn Controller) -> bool {
        let was_connected = object.is_connected();
        if was_connected {
            let previous = pcr().raise(SYNCH);
            let index = Self::index_of(object.vector()).unwrap();
            let slot = &self.slots[index];

            if slot.object(1).is_some() {
                // Chain surgery: removing the head promotes the second object; removing the second
                // just opens the slot. The line stays enabled either way.
                if slot.holds(0, object) {
                    slot.store(0, slot.object(1));
                }
                slot.store(1, None);
            } else if slot.holds(0, object) {
                // The last object on the vector: mask the line and clear the slot.
                controller.disable(object.vector());
                slot.store(0, None);
            } else {
                // The object is connected but not on this vector's slot — the state machine is
                // broken; refuse.
                pcr().lower(previous);
                return false;
            }
            object.connected.store(false, Ordering::SeqCst);
            pcr().lower(previous);
        }
        was_connected
    }

    /// Run `routine` with the object's service excluded (KeSynchronizeExecution; see
    /// [`InterruptObject::synchronize`]). Returns the routine's result.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn synchronize_execution(
        &self,
        object: &InterruptObject,
        routine: fn(usize) -> bool,
        context: usize,
    ) -> bool {
        object.synchronize(routine, context)
    }

    /// The table's audit: no vector may be enabled without a connected object, and no interrupt may
    /// be left half-served on the chip.
    pub fn audit(&self, controller: &mut dyn Controller) -> Result<(), &'static str> {
        for vector in IRQ_VECTORS {
            let connected = self.connected(vector)[0].is_some();
            let enabled = controller.is_enabled(vector);
            if enabled && !connected {
                return Err("interrupt line enabled without a connected object");
            }
        }
        if !controller.in_service_clear() {
            return Err("interrupt left in service on the chip");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::interrupt::irql::Irql;
    use crate::interrupt::test_support::{leak, object_at, FakeController};

    /// The vector band: 0x30-0xFF, every vector from the standard PC's first line to the APIC's
    /// top priority class, clear of the system services' gates (0x2A-0x2E).
    #[test]
    fn the_hardware_vector_band() {
        assert_eq!(FIRST_VECTOR, 0x30);
        assert_eq!(LAST_VECTOR, 0xFF);
        assert_eq!(VECTOR_COUNT, 208);
        assert_eq!(IRQ_VECTORS[0], FIRST_VECTOR);
        assert_eq!(IRQ_VECTORS[VECTOR_COUNT - 1], LAST_VECTOR);
        for (i, vector) in IRQ_VECTORS.iter().enumerate() {
            assert_eq!(*vector, FIRST_VECTOR + i as u8);
        }
        assert!(!IRQ_VECTORS.contains(&(crate::user::syscall::SYSCALL_VECTOR as u8)));
        // The standard PC's lines are the band's first sixteen.
        for line in 0..16 {
            assert!(IRQ_VECTORS.contains(&crate::hal::interrupt_vector(line)));
        }
    }

    /// The table connects anywhere in the band, the APIC's high classes too: a clock-class vector
    /// wires and enables like a line's.
    #[test]
    fn the_whole_band_connects() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();
        for vector in [0x3C, 0x93, 0xD1, LAST_VECTOR] {
            let object = leak(object_at(vector));
            assert!(table.connect(object, &mut controller));
            assert_eq!(table.classify(vector), VectorState::Connected);
            assert!(controller.is_enabled(vector));
        }
        assert_eq!(table.audit(&mut controller), Ok(()));
    }

    /// The validity gate: an over-scaled level, a synchronize level below the service level, or an
    /// out-of-band vector each leave the table and the controller untouched.
    #[test]
    fn invalid_parameters_are_refused_without_side_effects() {
        let mut controller = FakeController::new();

        // Level above the platform's scale.
        let mut over = object_at(FIRST_VECTOR);
        over.level = Irql(32);
        let table = VectorTable::zeroed();
        assert!(!table.connect(leak(over), &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR), VectorState::Unconnected);
        assert!(!controller.is_enabled(FIRST_VECTOR));

        // Synchronize level below the service level.
        let mut under = object_at(FIRST_VECTOR);
        under.synchronize_level = Irql(2);
        under.level = Irql(3);
        assert!(!table.connect(leak(under), &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR), VectorState::Unconnected);

        // A vector outside the hardware band.
        let outside = leak(object_at(0x2E));
        assert!(!table.connect(outside, &mut controller));
        assert_eq!(table.classify(0x2E), VectorState::Unknown);

        // Nothing was claimed, enabled, disabled, or ended.
        assert!(controller.claims.borrow().is_empty());
        assert!(controller.enables.borrow().is_empty());
        assert!(controller.disables.borrow().is_empty());
        assert!(controller.ends.borrow().is_empty());
    }

    /// Connect on an unconnected vector: the slot is wired, the line is enabled exactly once with
    /// the object's vector, and the object reports connected.
    #[test]
    fn connect_wires_the_slot_and_enables_the_line_once() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();
        let object = leak(object_at(FIRST_VECTOR + 4));

        assert!(table.connect(object, &mut controller));
        assert!(object.is_connected());
        assert_eq!(table.classify(FIRST_VECTOR + 4), VectorState::Connected);
        assert!(controller.is_enabled(FIRST_VECTOR + 4));
        assert_eq!(*controller.enables.borrow(), vec![FIRST_VECTOR + 4]);
    }

    /// A failing enable rolls the connect back: the slot is unwired, the object stays disconnected,
    /// and connect reports failure.
    #[test]
    fn a_failing_enable_rolls_the_connect_back() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();
        controller.fail_enable_for = Some(FIRST_VECTOR + 1);
        let object = leak(object_at(FIRST_VECTOR + 1));

        assert!(!table.connect(object, &mut controller));
        assert!(!object.is_connected());
        assert_eq!(table.classify(FIRST_VECTOR + 1), VectorState::Unconnected);
        assert!(!controller.is_enabled(FIRST_VECTOR + 1));
    }

    /// An already-connected object connects nowhere.
    #[test]
    fn a_double_connect_is_refused() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();
        let object = leak(object_at(FIRST_VECTOR + 2));

        assert!(table.connect(object, &mut controller));
        assert!(!table.connect(object, &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR + 2), VectorState::Connected);
        assert_eq!(controller.enables.borrow().len(), 1);
    }

    /// An object on the vector, sharable or not.
    fn sharable_at(vector: u8, shareable: bool) -> &'static InterruptObject {
        let mut object = object_at(vector);
        object.shareable = shareable;
        leak(object)
    }

    /// Sharing: a sharable newcomer with the same trigger mode joins the incumbent into a chain;
    /// anything incompatible is refused and changes nothing.
    #[test]
    fn a_compatible_newcomer_chains_onto_the_incumbent() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();

        let incumbent = sharable_at(FIRST_VECTOR + 9, true);
        assert!(table.connect(incumbent, &mut controller));

        // Compatible: both sharable, both edge-triggered.
        let newcomer = sharable_at(FIRST_VECTOR + 9, true);
        assert!(table.connect(newcomer, &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR + 9), VectorState::Chained);

        // The refusal matrix: not shareable, mode mismatch, or a third object (the chain is two).
        let third = sharable_at(FIRST_VECTOR + 9, true);
        assert!(!table.connect(third, &mut controller));

        let not_sharable = sharable_at(FIRST_VECTOR + 9, false);
        assert!(!table.connect(not_sharable, &mut controller));

        // A mode mismatch: incumbent edge, newcomer level.
        let table2 = VectorTable::zeroed();
        let mut incumbent2 = object_at(FIRST_VECTOR + 9);
        incumbent2.shareable = true;
        incumbent2.level_triggered = true;
        assert!(table2.connect(leak(incumbent2), &mut controller));
        let edge_newcomer = sharable_at(FIRST_VECTOR + 9, true);
        assert!(!table2.connect(edge_newcomer, &mut controller));
        assert_eq!(table2.classify(FIRST_VECTOR + 9), VectorState::Connected);
    }

    /// Disconnect: removing the only object masks the line and clears the slot; an unconnected
    /// object reports false.
    #[test]
    fn disconnect_masks_the_line_and_clears_the_slot() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();
        let object = leak(object_at(FIRST_VECTOR + 3));

        assert!(table.connect(object, &mut controller));
        assert!(table.disconnect(object, &mut controller));
        assert!(!object.is_connected());
        assert_eq!(table.classify(FIRST_VECTOR + 3), VectorState::Unconnected);
        assert!(!controller.is_enabled(FIRST_VECTOR + 3));
        assert_eq!(*controller.disables.borrow(), vec![FIRST_VECTOR + 3]);

        // Disconnecting an unconnected object reports false.
        assert!(!table.disconnect(object, &mut controller));
    }

    /// Chain surgery: removing the head promotes the second object; removing the second opens the
    /// slot; removing the last of all masks the line. The line stays enabled while any object
    /// remains.
    #[test]
    fn chain_surgery_head_second_and_last() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();

        let head = sharable_at(FIRST_VECTOR + 7, true);
        let tail = sharable_at(FIRST_VECTOR + 7, true);
        assert!(table.connect(head, &mut controller));
        assert!(table.connect(tail, &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR + 7), VectorState::Chained);

        // Removing the head promotes the tail; the line stays on.
        assert!(table.disconnect(head, &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR + 7), VectorState::Connected);
        assert!(controller.is_enabled(FIRST_VECTOR + 7));
        assert!(controller.disables.borrow().is_empty());

        // Removing the last object masks the line.
        assert!(table.disconnect(tail, &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR + 7), VectorState::Unconnected);
        assert!(!controller.is_enabled(FIRST_VECTOR + 7));

        // And the tail-removal case: head stays, slot opens.
        let head2 = sharable_at(FIRST_VECTOR + 7, true);
        let tail2 = sharable_at(FIRST_VECTOR + 7, true);
        assert!(table.connect(head2, &mut controller));
        assert!(table.connect(tail2, &mut controller));
        assert!(table.disconnect(tail2, &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR + 7), VectorState::Connected);
        assert!(controller.is_enabled(FIRST_VECTOR + 7));
        assert_eq!(controller.disables.borrow().len(), 1);
    }

    /// The four-way classification over the table: unconnected, connected, chained — and unknown
    /// outside the band.
    #[test]
    fn classification_is_the_four_way_state() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();

        assert_eq!(table.classify(FIRST_VECTOR + 5), VectorState::Unconnected);
        assert_eq!(table.classify(0x05), VectorState::Unknown);
        assert_eq!(table.classify(0x2E), VectorState::Unknown);
        assert_eq!(table.classify(0x2F), VectorState::Unknown);
        assert_eq!(table.classify(0x40), VectorState::Unconnected);

        let one = sharable_at(FIRST_VECTOR + 5, true);
        assert!(table.connect(one, &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR + 5), VectorState::Connected);

        let two = sharable_at(FIRST_VECTOR + 5, true);
        assert!(table.connect(two, &mut controller));
        assert_eq!(table.classify(FIRST_VECTOR + 5), VectorState::Chained);
    }

    /// The connect/disconnect state machine can never leave a line enabled without a connected
    /// object (the audit).
    #[test]
    fn no_line_enabled_without_an_object() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();
        assert_eq!(table.audit(&mut controller), Ok(()));

        let object = leak(object_at(FIRST_VECTOR + 11));
        assert!(table.connect(object, &mut controller));
        assert_eq!(table.audit(&mut controller), Ok(()));
        assert!(table.disconnect(object, &mut controller));
        assert_eq!(table.audit(&mut controller), Ok(()));

        // An enable without a connect (a controller gone rogue) is what the audit exists to catch.
        controller.enabled[(FIRST_VECTOR + 11 - FIRST_VECTOR) as usize] = true;
        assert!(table.audit(&mut controller).is_err());
    }

    /// Connect and disconnect run raised to the synchronize level, masked, and lower back: the
    /// processor's ledger balances, and interrupts are enabled again after.
    #[test]
    fn connect_and_disconnect_raise_to_the_synchronize_level_and_back() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();
        let object = leak(object_at(FIRST_VECTOR + 12));
        assert!(table.connect(object, &mut controller));
        assert!(table.disconnect(object, &mut controller));
        let pcr = crate::pcr::pcr();
        assert_eq!(pcr.current(), crate::interrupt::irql::PASSIVE);
        assert!(pcr.interrupts_enabled());
        assert_eq!(pcr.audit(), Ok(()));
    }

    struct SyncProbe {
        level: RefCell<Option<Irql>>,
        lock: RefCell<Option<bool>>,
    }

    thread_local! {
        static SYNC_OBJECT: RefCell<*const InterruptObject> =
            RefCell::new(core::ptr::null());
        static SYNC_PROBE: RefCell<*mut SyncProbe> = RefCell::new(core::ptr::null_mut());
    }

    fn sync_routine(_context: usize) -> bool {
        // The thread-locals hold the raw pointers the probe reads.
        let level = crate::pcr::pcr().current();
        let locked = SYNC_OBJECT.with(|o| unsafe { (*(*o.borrow())).lock.is_held_here() });
        SYNC_PROBE.with(|p| unsafe {
            let probe = &mut *(*p.borrow());
            *probe.level.borrow_mut() = Some(level);
            *probe.lock.borrow_mut() = Some(locked);
        });
        true
    }

    /// Synchronize: the routine runs raised to the object's synchronize level, under the object's
    /// lock, with the level lowered back after.
    #[test]
    fn synchronize_runs_raised_and_locked() {
        let table = VectorTable::zeroed();
        let mut object = object_at(FIRST_VECTOR + 2);
        object.synchronize_level = Irql(8);
        let mut probe = SyncProbe {
            level: RefCell::new(None),
            lock: RefCell::new(None),
        };
        SYNC_OBJECT.with(|o| *o.borrow_mut() = &object as *const InterruptObject);
        SYNC_PROBE.with(|p| *p.borrow_mut() = &mut probe as *mut SyncProbe);

        assert!(table.synchronize_execution(&object, sync_routine, 0));
        assert_eq!(
            *probe.level.borrow(),
            Some(Irql(8)),
            "raised during the routine"
        );
        assert_eq!(
            *probe.lock.borrow(),
            Some(true),
            "the lock is held during the routine"
        );
        assert_eq!(
            crate::pcr::pcr().current(),
            crate::interrupt::irql::PASSIVE,
            "lowered after"
        );
        assert!(!object.lock.is_held(), "the lock is released after");
    }
}
