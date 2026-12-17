//! The driver development kit: the layouts the kernel and its driver images share, so both
//! compile the same definitions — the block-device contract ([`block`], with the host tests'
//! in-memory devices in [`memory`]), the driver-model and IRP structures in Windows 2000's x86
//! layout ([`driver_model`], with the `IRP_MJ_*` codes in [`irp`]), and, on the kernel target, the
//! spine hooks ([`spine`]) a driver crate calls to reach the kernel's block registry, pool and
//! locking without depending on the kernel crate.
//!
//! Built two ways, as the kernel is: no_std for the kernel target (the image a driver links
//! against), and with std on the host, where the unit tests run (`make run-tests`) and the
//! host-only `memory` module's Mutex lives. The status codes ([`status`]) are typed here as well,
//! over rtl's raw table, so both sides name the same constants. The C library's memory routines
//! ([`c_lib`]) ride along on the kernel target, so the kernel's link and every driver image's
//! link get them.

#![cfg_attr(target_arch = "x86", no_std)]

pub mod block;
#[cfg(target_arch = "x86")]
mod c_lib;
pub mod driver_model;
pub mod irp;
#[cfg(not(target_arch = "x86"))]
pub mod memory;
#[cfg(target_arch = "x86")]
pub mod spine;
pub mod status;
