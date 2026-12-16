//! The structures a legacy driver reads and writes, in Windows 2000's x86 layout: the `ddk`
//! crate carries them (as `ddk::driver_model`), so the kernel's I/O manager and a loaded driver
//! image compile the same definitions. Re-exported here as `dev::ntddk`, where the I/O manager
//! ([`super::io`]) fills them.

pub use ddk::driver_model::*;
