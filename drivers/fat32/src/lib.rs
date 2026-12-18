//! The FAT32 volume: the boot sector's decode and gate list, the mount state, the File Allocation
//! Table's entries, and file lookup, reads and writes, all through a block device.
//!
//! This is the `drivers/fat32` crate: the same code the kernel's bootstrap reader links (as
//! `fs::fat32`, mounted at boot) and a loaded `fastfat.sys` driver image links, over the shared
//! layouts in `ddk` — the block contract ([`ddk::block`]) and, on the kernel target, the spine
//! hooks ([`ddk::spine`]) for the registry, the pool and the volume lock.
//!
//! The logic is pure over `&dyn BlockDevice`, so the host tests run it against in-memory volumes;
//! the boot mounts the first registered partition and keeps it for later users (`volume`). The
//! on-disk structures' little-endian fields are [`raw`], the boot sector and its gates
//! [`boot_sector`], the mount state and cluster math [`layout`], the sector caches [`cache`], the
//! entry decode [`fat`], the mount and the boot volume [`volume`], directory records [`dirent`],
//! path components [`path`], the directory walk with its long names [`dir`], path lookup
//! [`lookup`], the chain read [`read`], the runs a file's clusters make [`extent`], the writes
//! (allocation, data, sizes and directory entries) [`write`], the FSInfo sector's free-cluster
//! hints [`fsinfo`], and the host tests' shared volumes, devices, and captured sectors
//! [`fixtures`].

// no_std in the images (the kernel's and a driver's); std on the host, where the unit tests run
// and where the crates under test build this one with `test-fixtures` for their own tests.
#![cfg_attr(all(not(test), not(feature = "test-fixtures")), no_std)]

pub mod boot_sector;
pub mod cache;
pub mod dir;
pub mod dirent;
pub mod extent;
pub mod fat;
#[cfg(any(test, feature = "test-fixtures"))]
pub mod fixtures;
pub mod fsinfo;
pub mod layout;
pub mod lookup;
pub mod path;
pub mod raw;
pub mod read;
pub mod volume;
pub mod write;
