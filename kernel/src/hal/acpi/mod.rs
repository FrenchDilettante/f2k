//! The ACPI tables, read without AML: where the HAL learns the machine's processors, interrupt
//! controllers, timers and fixed hardware, as Windows 2000's halmacpi.dll does from the MADT and
//! the FADT before it chooses how to deliver interrupts.
//!
//! - [`rsdp`]: the root pointer (the boot record's, or the BIOS search) and its checksums.
//! - [`sdt`]: the common table header, checksums, the root tables' entries, generic addresses.
//! - [`tables`]: the walk from the pointer to every table, each checked, the first good one of each
//!   signature parsed into a kernel-owned copy.
//! - [`madt`], [`fadt`], [`hpet`], [`mcfg`]: the tables the HAL reads.
//! - [`report`]: the walk as `acpi:` lines on COM1.
//! - `target`: the walk at boot, through the MMIO region, and its result kept.
//!
//! Physical addresses are 64-bit throughout: a table or register above 4 GiB is recorded and
//! reported as the firmware gave it, though without PAE it cannot be mapped yet.

// The copies' readers are the slices after this one (the APIC personality, the timers, the
// keyboard probe and the reset path); until they land, the target build reads only the report.
#![cfg_attr(not(test), allow(dead_code))]

pub mod fadt;
pub mod hpet;
pub mod madt;
pub mod mcfg;
pub mod report;
pub mod rsdp;
pub mod sdt;
pub mod tables;
#[cfg(target_arch = "x86")]
mod target;

#[cfg(target_arch = "x86")]
#[allow(unused_imports)]
pub use target::{found, init};
