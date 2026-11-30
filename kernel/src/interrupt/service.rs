//! Servicing a delivered vector: the claim protocol over the vector table and the controller seam.

use super::{Claim, Controller, VectorTable};
use crate::interrupt::irql::HIGH;

/// What servicing a delivered vector did.
pub enum Outcome {
    /// A connected object's service ran, and the interrupt was ended (level lowered, chip
    /// acknowledged).
    Served,
    /// The interrupt was spurious and was dropped.
    Spurious,
    /// A real interrupt arrived on a vector with no connected object — the masked-line invariant
    /// is broken. The interrupt was ended, but the caller must treat this as a kernel bug.
    Unexpected,
}

/// Service a delivered vector through the claim protocol: claim (which settles the spurious
/// question and raises the level), run the connected services, end (which lowers and acknowledges).
///
/// A spurious interrupt is dropped: no service runs, the level never moved, the chip was
/// acknowledged exactly as its quirk demands. A real interrupt on an unconnected vector is ended
/// properly but reported [`Outcome::Unexpected`] — the caller treats it as a kernel bug.
pub fn service_interrupt(
    table: &VectorTable,
    controller: &mut dyn Controller,
    vector: u8,
) -> Outcome {
    let [first, second] = table.connected(vector);
    let level = match first {
        Some(object) => object.level(),
        None => {
            // No object: claim at the highest level. Spurious is the expected outcome (the chip's
            // quirk can deliver a spurious vector whose line was never enabled).
            match controller.claim(vector, HIGH) {
                Claim::Spurious => return Outcome::Spurious,
                Claim::Accepted(previous) => {
                    controller.end(previous, vector);
                    return Outcome::Unexpected;
                }
            }
        }
    };

    match controller.claim(vector, level) {
        Claim::Spurious => Outcome::Spurious,
        Claim::Accepted(previous) => {
            // Run the connected services in order; every object on a shared vector gets the
            // interrupt.
            for object in [first, second].into_iter().flatten() {
                object.serve(previous, level);
            }
            controller.end(previous, vector);
            Outcome::Served
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::interrupt::irql::{Irql, OldIrql};
    use crate::interrupt::test_support::{leak, object_at, FakeController, SERVICE_CALLS};
    use crate::interrupt::{InterruptObject, FIRST_VECTOR};
    use crate::level::{At, Clock, Ide, Keyboard, Level};
    use crate::pcr::pcr;

    /// The claim protocol: an accepted claim is followed by exactly one end (the service ran
    /// first); a spurious claim by none — no service, no raise, nothing acknowledged beyond what
    /// the controller already owned.
    #[test]
    fn the_claim_protocol_pairs_one_end_with_each_acceptance() {
        let table = VectorTable::zeroed();
        let mut controller = FakeController::new();
        let object = leak(object_at(FIRST_VECTOR));
        assert!(table.connect(object, &mut controller));

        // A real interrupt: acknowledged in-service, then served.
        controller.acknowledge(FIRST_VECTOR);
        SERVICE_CALLS.with(|calls| calls.borrow_mut().clear());
        let outcome = service_interrupt(&table, &mut controller, FIRST_VECTOR);
        assert!(matches!(outcome, Outcome::Served));
        assert_eq!(controller.ends.borrow().len(), 1);
        assert_eq!(SERVICE_CALLS.with(|c| c.borrow().len()), 1);
        assert_eq!(pcr().current(), crate::interrupt::irql::PASSIVE);
        assert!(controller.in_service_clear());

        // A spurious interrupt: nothing in service, nothing claimed beyond the probe, nothing
        // ended, no service run.
        SERVICE_CALLS.with(|calls| calls.borrow_mut().clear());
        let outcome = service_interrupt(&table, &mut controller, FIRST_VECTOR);
        assert!(matches!(outcome, Outcome::Spurious));
        assert_eq!(controller.ends.borrow().len(), 1, "no new end");
        assert_eq!(SERVICE_CALLS.with(|c| c.borrow().len()), 0);
        assert_eq!(pcr().current(), crate::interrupt::irql::PASSIVE);

        // A real interrupt on an unconnected vector: ended properly, but reported as the kernel bug
        // it is.
        let mut controller2 = FakeController::new();
        controller2.acknowledge(FIRST_VECTOR + 6);
        let outcome = service_interrupt(&table, &mut controller2, FIRST_VECTOR + 6);
        assert!(matches!(outcome, Outcome::Unexpected));
        assert_eq!(controller2.ends.borrow().len(), 1);
        assert!(controller2.in_service_clear());
    }

    /// A controller that claims through the processor's own ledger, as the kernel's does.
    struct LedgerLine {
        in_service: bool,
    }

    impl Controller for LedgerLine {
        fn claim(&mut self, _vector: u8, level: Irql) -> Claim {
            if self.in_service {
                Claim::Accepted(crate::pcr::pcr().raise(level))
            } else {
                Claim::Spurious
            }
        }

        fn end(&mut self, previous: OldIrql, _vector: u8) {
            crate::pcr::pcr().end_claim(previous, || self.in_service = false);
        }

        fn enable(&mut self, _vector: u8) -> bool {
            true
        }

        fn disable(&mut self, _vector: u8) {}

        fn is_enabled(&mut self, _vector: u8) -> bool {
            true
        }

        fn in_service_clear(&mut self) -> bool {
            !self.in_service
        }
    }

    thread_local! {
        /// The level the clock service saw, and its count of ticks.
        static CLOCK_SEEN: std::cell::Cell<Option<Irql>> = const { std::cell::Cell::new(None) };
        static TICKS: &'static crate::level::LevelCell<Clock, u32> =
            Box::leak(Box::new(crate::level::LevelCell::new(0)));
    }

    fn counting_clock_service(at_clock: &mut At<Clock>, _context: usize) -> bool {
        CLOCK_SEEN.with(|seen| seen.set(Some(crate::pcr::pcr().current())));
        TICKS.with(|ticks| *ticks.get(at_clock) += 1);
        true
    }

    /// A clock-level object's service is handed the clock token once the claim has raised the
    /// processor to the clock level, and reaches clock-level state with it; the end lowers back.
    #[test]
    fn a_clock_service_is_handed_its_token_after_the_claim() {
        let object = leak(InterruptObject::at_clock(
            counting_clock_service,
            0,
            FIRST_VECTOR,
            false,
            false,
        ));
        let table = VectorTable::zeroed();
        let mut line = LedgerLine { in_service: false };
        assert!(table.connect(object, &mut line));

        for _ in 0..2 {
            line.in_service = true;
            assert!(matches!(
                service_interrupt(&table, &mut line, FIRST_VECTOR),
                Outcome::Served
            ));
        }
        assert_eq!(CLOCK_SEEN.with(|seen| seen.get()), Some(Clock::irql()));
        assert_eq!(crate::pcr::pcr().current(), crate::interrupt::irql::PASSIVE);
        let ticks =
            crate::level::raised::<Clock, _>(|at_clock| TICKS.with(|ticks| *ticks.get(at_clock)));
        assert_eq!(ticks, 2);
    }

    thread_local! {
        /// The levels the device services saw.
        static DEVICE_SEEN: RefCell<Vec<Irql>> = const { RefCell::new(Vec::new()) };
    }

    fn keyboard_service(_: &mut At<Keyboard>, _context: usize) -> bool {
        DEVICE_SEEN.with(|seen| seen.borrow_mut().push(crate::pcr::pcr().current()));
        true
    }

    fn ide_service(_: &mut At<Ide>, _context: usize) -> bool {
        DEVICE_SEEN.with(|seen| seen.borrow_mut().push(crate::pcr::pcr().current()));
        true
    }

    /// The device objects are served at their own levels, the keyboard's and the disk's, and
    /// handed those levels' tokens.
    #[test]
    fn device_services_are_handed_their_levels_tokens() {
        let keyboard = leak(InterruptObject::at_keyboard(
            keyboard_service,
            0,
            FIRST_VECTOR + 1,
            false,
            false,
        ));
        let disk = leak(InterruptObject::at_ide(
            ide_service,
            0,
            FIRST_VECTOR + 14,
            false,
            false,
        ));
        assert_eq!(keyboard.level(), Keyboard::irql());
        assert_eq!(disk.synchronize_level(), Ide::irql());
        let table = VectorTable::zeroed();
        let mut line = LedgerLine { in_service: false };
        assert!(table.connect(keyboard, &mut line));
        assert!(table.connect(disk, &mut line));
        for vector in [FIRST_VECTOR + 1, FIRST_VECTOR + 14] {
            line.in_service = true;
            assert!(matches!(
                service_interrupt(&table, &mut line, vector),
                Outcome::Served
            ));
        }
        assert_eq!(
            DEVICE_SEEN.with(|seen| seen.take()),
            vec![Keyboard::irql(), Ide::irql()]
        );
        assert_eq!(crate::pcr::pcr().current(), crate::interrupt::irql::PASSIVE);
    }

    /// A typed service claimed at a level other than its own is refused: its token would be a lie.
    #[test]
    #[should_panic(expected = "claimed at another level")]
    fn a_typed_service_claimed_at_another_level_is_refused() {
        // The keyboard's object shares a vector behind an object at another level, which sets the
        // claim's level.
        let mut first = object_at(FIRST_VECTOR + 1);
        first.shareable = true;
        let mut keyboard =
            InterruptObject::at_keyboard(keyboard_service, 0, FIRST_VECTOR + 1, false, true);
        keyboard.shareable = true;
        let table = VectorTable::zeroed();
        let mut line = LedgerLine { in_service: false };
        assert!(table.connect(leak(first), &mut line));
        assert!(table.connect(leak(keyboard), &mut line));
        line.in_service = true;
        service_interrupt(&table, &mut line, FIRST_VECTOR + 1);
    }
}
