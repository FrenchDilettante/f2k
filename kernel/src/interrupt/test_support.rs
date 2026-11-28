//! Test support shared by the interrupt core's tests: a fake controller, a recording service, and
//! objects the table can keep.

use std::cell::RefCell;

use super::{initialize, Claim, Controller, InterruptObject, FIRST_VECTOR, VECTOR_COUNT};
use crate::interrupt::irql::{Irql, OldIrql};
use crate::pcr::pcr;

/// A fake controller: per-line enable/in-service bits, and a log of the claim/end/enable/disable
/// calls. It claims through the processor's own ledger, as the kernel's does, so a service runs at
/// the level its object's lock wants.
pub(super) struct FakeController {
    pub(super) enabled: [bool; VECTOR_COUNT],
    in_service: [bool; VECTOR_COUNT],
    pub(super) fail_enable_for: Option<u8>,
    pub(super) claims: RefCell<Vec<(u8, Irql)>>,
    pub(super) ends: RefCell<Vec<(Irql, u8)>>,
    pub(super) enables: RefCell<Vec<u8>>,
    pub(super) disables: RefCell<Vec<u8>>,
}

impl FakeController {
    pub(super) fn new() -> Self {
        Self {
            enabled: [false; VECTOR_COUNT],
            in_service: [false; VECTOR_COUNT],
            fail_enable_for: None,
            claims: RefCell::new(Vec::new()),
            ends: RefCell::new(Vec::new()),
            enables: RefCell::new(Vec::new()),
            disables: RefCell::new(Vec::new()),
        }
    }

    /// Acknowledge a line (set its in-service bit), as the CPU's interrupt-acknowledge cycle
    /// would.
    pub(super) fn acknowledge(&mut self, vector: u8) {
        self.in_service[(vector - FIRST_VECTOR) as usize] = true;
    }

    /// Drop a line's in-service bit (as an end would).
    fn complete(&mut self, vector: u8) {
        self.in_service[(vector - FIRST_VECTOR) as usize] = false;
    }
}

impl Controller for FakeController {
    fn claim(&mut self, vector: u8, level: Irql) -> Claim {
        self.claims.borrow_mut().push((vector, level));
        if self.in_service[(vector - FIRST_VECTOR) as usize] {
            Claim::Accepted(pcr().raise(level))
        } else {
            Claim::Spurious
        }
    }

    fn end(&mut self, previous: OldIrql, vector: u8) {
        pcr().end_claim(previous, || self.complete(vector));
        self.ends.borrow_mut().push((previous.level(), vector));
    }

    fn enable(&mut self, vector: u8) -> bool {
        self.enables.borrow_mut().push(vector);
        if self.fail_enable_for == Some(vector) {
            return false;
        }
        self.enabled[(vector - FIRST_VECTOR) as usize] = true;
        true
    }

    fn disable(&mut self, vector: u8) {
        self.disables.borrow_mut().push(vector);
        self.enabled[(vector - FIRST_VECTOR) as usize] = false;
    }

    fn is_enabled(&mut self, vector: u8) -> bool {
        self.enabled[(vector - FIRST_VECTOR) as usize]
    }

    fn in_service_clear(&mut self) -> bool {
        self.in_service.iter().all(|&bit| !bit)
    }
}

/// The service recorder: logs each call's context. No other service records, so a call logged
/// here identifies the service as this one.
thread_local! {
    pub(super) static SERVICE_CALLS: RefCell<Vec<usize>> = RefCell::new(Vec::new());
}

pub(super) fn recording_service(_object: &InterruptObject, context: usize) -> bool {
    SERVICE_CALLS.with(|calls| calls.borrow_mut().push(context));
    true
}

/// An initialized object at the given vector.
pub(super) fn object_at(vector: u8) -> InterruptObject {
    let mut object = InterruptObject::zeroed();
    initialize(
        &mut object,
        recording_service,
        0x1234,
        vector,
        Irql(3),
        Irql(3),
        false,
        false,
    );
    object
}

/// An object the table can keep: leaked, as the kernel's are statics.
pub(super) fn leak(object: InterruptObject) -> &'static InterruptObject {
    Box::leak(Box::new(object))
}
