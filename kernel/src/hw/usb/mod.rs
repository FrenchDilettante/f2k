//! The USB host controller drivers: the functions a PCI scan finds of the USB host controller
//! classes, claimed and brought up by their driver.
//!
//! - [`uhci`]: the UHCI driver's skeleton — probe by PCI class 0x0C0300 (and 0x0C0310), take the
//!   I/O BAR (BAR4), read the capability registers, reset the controller (USBCMD GRESET then
//!   HCRESET), build the frame list in a common buffer, enable the frame-list interrupt through the
//!   routed pin, and report each step on COM1 like the PCI enumeration does. No devices, no hub, no
//!   transfers beyond the frame list running.
//!
//! The binding itself is the device tree's ([`crate::dev`]): when the tree is filled from the
//! boot's PCI scan, every host-controller node goes to [`init`], which hands it to its driver's
//! probe in enumeration order.

pub mod uhci;

/// Bind the host-controller drivers to their nodes of `nodes`: every USB host-controller class
/// node goes to the UHCI probe. On target only (it drives real ports, a common buffer and the
/// routed interrupt); the host tests run the driver's register machine over a simulated
/// register file instead.
#[cfg(target_arch = "x86")]
pub fn init(nodes: &crate::dev::Nodes) {
    uhci::init(nodes);
}
