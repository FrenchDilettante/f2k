//! File systems over block devices, the named-pipe file system, and the open files programs read
//! through them.
//!
//! The FAT32 file system is the `drivers/fat32` crate — the same code a loaded `fat32.sys` driver
//! image links — re-exported here as `fs::fat32`, so the kernel's consumers (the boot volume's
//! mount, the file services) keep their paths. The bootstrap reader's glue (the spine hooks the
//! crate calls on the kernel target) is [`bootvol`].

pub use fat32;
#[cfg(target_arch = "x86")]
pub(crate) mod bootvol;
pub mod file;
pub mod io;
pub mod npfs;
pub mod pipes;
pub mod search;
