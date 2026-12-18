//! File systems over block devices, the named-pipe file system, and the open files programs read
//! through them.
//!
//! The FAT32 file system is the `drivers/fat32` crate — the same code a loaded `fastfat.sys` driver
//! image links — re-exported here as `fs::fat32`, so the kernel's consumers (the boot volume's
//! mount, the file services) keep their paths. The bootstrap reader's glue (the spine hooks the
//! crate calls on the kernel target) is [`bootvol`]; the general volume the file services run on
//! — the loaded driver's when one mounted one, else the bootstrap volume's — is [`volume`].

pub use fat32;
#[cfg(target_arch = "x86")]
pub(crate) mod bootvol;
pub mod file;
pub mod io;
pub mod npfs;
pub mod pipes;
pub mod search;
/// The general volume: the volume the file services run on — the loaded driver's when one
/// mounted one, else the bootstrap volume's.
pub mod volume;
