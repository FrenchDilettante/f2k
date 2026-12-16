//! The device tree, and the I/O manager the legacy drivers run under.
//!
//! A bus scan (today the PCI scan in [`crate::hw::pci`]) becomes a fixed-capacity registry of
//! [`DeviceNode`]s ([`Nodes`]): each node carries its bus and bus address, its hardware IDs, its
//! BARs, and its interrupt — the pin, the routed ISA line, and the vector the HAL's vector mapping
//! gives the line, through the routing table in [`routing`] ([`crate::hal::interrupt_vector`]).
//! [`Nodes::from_pci`] builds the registry from the scan's device table and PIRQ routes. The
//! built-in bus drivers claim their nodes by class as the registry is filled (today the USB host
//! controller driver, [`crate::hw::usb`], over [`Nodes::of_class`]); the drivers F2K loads are
//! legacy ones, which [`io`] loads and runs, their structures in Windows 2000's layout
//! ([`ntddk`]) and their exports in [`ntoskrnl`].

pub mod exports;
pub mod fsd;
pub mod io;
pub mod irp;
pub mod loader;
pub mod ntddk;
pub mod ntoskrnl;
pub mod routing;
mod tree;

pub use tree::*;
