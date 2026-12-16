//! Block devices: the description and read contract every storage device implements — the layout
//! the `ddk` crate carries and every driver crate's file system shares (re-exported here as
//! `block::BlockDevice` and friends) — plus the kernel's own pieces around it: partition views
//! over a device ([`partition`]), the device registry the boot fills ([`registry`]), the
//! per-device lock that queues concurrent readers ([`lock`]), the RAM disk over a boot module
//! ([`ramdisk`]), and in-memory devices for the host tests ([`memory`], from the ddk).
//!
//! Everything that stores sectors — the IDE disk and the test boots' RAM disk today; later CD
//! media, SATA, NVMe, USB — sits behind [`BlockDevice`], so the consumers (the partition walk now,
//! the filesystems and the file API later) never know which controller holds the data. The
//! description carries what the Windows device queries will report (drive type, size,
//! removable, read-only, the bus); the internal shape is the kernel's own.
//!
//! The read contract, for every device:
//!
//! - the buffer holds whole sectors (anything else is a contract violation: panic),
//! - a run that leaves the device fails with `STATUS_INVALID_PARAMETER` before any I/O,
//! - device failures surface as the device's NT status,
//! - the caller blocks until the transfer completes.

pub mod lock;
#[cfg(test)]
pub use ddk::memory;
pub mod partition;
pub mod ramdisk;
pub mod registry;

pub use ddk::block::{check_request, BlockDevice, BusType, CacheFlush, DeviceInfo, DeviceKind};
