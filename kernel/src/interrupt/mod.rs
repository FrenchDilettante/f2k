//! The interrupt core: interrupt objects, the vector table, and the interrupt claim protocol, with
//! the level discipline ([`irql`]), the deferred procedure call queue ([`dpc`]), and the interval
//! clock ([`clock`]).
//!
//! A driver connects an interrupt object to a hardware vector; connect wires the vector's slot and
//! enables (unmasks) its line, disconnect masks the line and clears the slot. An unconnected
//! vector's line stays masked, so its stub can never be reached by a real interrupt — reaching one
//! means the kernel's own invariant is broken. Two sharable objects with the same trigger mode may
//! share a vector; the pair is served in order.
//!
//! Everything the core knows about the chip arrives through the [`Controller`] seam: claim probes
//! the delivered interrupt (a spurious one, the chip's acknowledge-time quirk, is dropped without
//! raising anything; the controller performs the partial acknowledgment the quirk demands), end
//! acknowledges and lowers back, enable/disable drive the line masks. On target the seam is the
//! HAL's ([`crate::hal::SystemInterrupts`] over the platform's controller); host tests use fakes.

pub mod clock;
mod controller;
pub mod dpc;
pub mod irql;
#[cfg(all(target_arch = "x86", feature = "test-hooks"))]
mod nest_smoke;
mod object;
pub mod reserved;
mod service;
#[cfg(all(target_arch = "x86", feature = "test-hooks"))]
mod smoke;
#[cfg(target_arch = "x86")]
mod system;
#[cfg(test)]
mod test_support;
mod vector;

pub use self::controller::{Claim, Controller};
#[cfg(all(target_arch = "x86", feature = "test-hooks"))]
pub use self::nest_smoke::run as nest_smoke;
#[cfg(test)]
pub use self::object::initialize;
pub use self::object::InterruptObject;
pub use self::service::{service_interrupt, Outcome};
#[cfg(all(target_arch = "x86", feature = "test-hooks"))]
pub use self::smoke::run as smoke;
#[cfg(target_arch = "x86")]
pub use self::system::dispatch;
#[cfg(target_arch = "x86")]
// `audit` has no caller outside the irq-smoke diagnostic; the subsystem API stays complete.
#[allow(unused_imports)]
pub use self::system::{
    audit,
    clock_requested,
    connect,
    connect_line,
    init,
    spurious_count,
    table,
};
// The band's last vector, its vector list and the slot states have no caller outside the core
// yet; the table's API stays complete.
#[allow(unused_imports)]
pub use self::vector::{VectorState, IRQ_VECTORS, LAST_VECTOR};
pub use self::vector::{VectorTable, FIRST_VECTOR, VECTOR_COUNT};
