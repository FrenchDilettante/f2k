//! The I/O request packet's major function codes (`IRP_MJ_*`), carried by the `ddk` crate (as
//! `ddk::irp`) so a loaded driver image and the kernel's I/O manager name the same codes.
//! Re-exported here as `dev::irp`. The packet itself, its stack locations and their lives are the
//! I/O manager's ([`super::io`]).

pub use ddk::irp::*;
