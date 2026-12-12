// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The controller seam: everything the interrupt core knows about the chip. Claim settles whether
//! a delivered interrupt is spurious and raises the level; end acknowledges and lowers back;
//! enable and disable drive the line masks.

use crate::interrupt::irql::{Irql, OldIrql};

/// The claim verdict of a delivered interrupt.
pub enum Claim {
    /// A real interrupt: the level was raised to the object's level; the claimer must run the
    /// service and then end it ([`Controller::end`]) exactly once. Carries what the raise found.
    Accepted(OldIrql),
    /// A spurious interrupt: nothing was raised, and the controller has already performed whatever
    /// partial acknowledgment the chip's quirk demands. The claimer must do nothing at all.
    Spurious,
}

/// The hardware seam: everything the core knows about the chip.
pub trait Controller {
    /// Claim a delivered vector at the given level: probe the interrupt, raise the level, and
    /// return what the raise found — or report the interrupt spurious (nothing raised).
    fn claim(&mut self, vector: u8, level: Irql) -> Claim;
    /// End a claimed interrupt: acknowledge the chip, then lower back to the recorded level. The
    /// acknowledgment comes first, while interrupts are still masked: the lower may re-enable
    /// them, and an interrupt taken there may switch threads before this exit resumes.
    fn end(&mut self, previous: OldIrql, vector: u8);
    /// Enable (unmask) the vector's line; false if it could not be.
    fn enable(&mut self, vector: u8) -> bool;
    /// Disable (mask) the vector's line.
    fn disable(&mut self, vector: u8);
    /// Whether the vector's line is enabled.
    fn is_enabled(&mut self, vector: u8) -> bool;
    /// Whether no interrupt is left half-served on the chip.
    fn in_service_clear(&mut self) -> bool;
}
