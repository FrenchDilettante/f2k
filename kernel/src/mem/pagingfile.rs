//! The paging file: the boot volume's disposable backing store for pages paged out of memory.
//!
//! The boot takes over the file an earlier boot (or the disk's build) left, making one only when
//! there is none — its contents are never needed across boots, so it carries no header, there is
//! no recovery and nothing is cleared — sized from the volume's free space, and laid out
//! as a flat array of 4 KiB pages: slot `s` lives at byte offset `s * 4096`. Slot 0 is reserved
//! and never handed out, so a zero slot index reads as "no page". Which slots are allocated is
//! kept in an in-memory bitmap; the disk I/O itself goes through [`PageStore`], which the kernel
//! wires to the boot volume's file layer and host tests drive over a RAM disk.
//!
//! The file grows in fixed chunks ([`PagingFile::extend`]) when the allocator runs out, which is
//! also what raises the commit limit: the limit is memory plus the paging file's size in pages
//! ([`PagingFile::pages`]).

// The boot wires the module to the boot volume's file layer (`store`, `boot`: the target's); the
// parts nothing calls yet on the target build see only the host tests' calls.
//
// - `slots`: the file over its store, its slots' bitmap, its growth and its page I/O.
// - `store`: the boot volume's store and the system's one paging file behind its lock (target).
// - `rules`: NtCreatePagingFile's size rules and the size a file is made at.
// - `open`: the memory manager's open of a paging file, the boot's and NtCreatePagingFile's
//   (target).
// - `boot`: the boot's sizing and its own file, on a boot without smss.
#![cfg_attr(not(test), allow(dead_code))]

use super::paging::PAGE_SIZE;

/// One page of the paging file, and of its slot index space: 4 KiB.
pub const PAGE_BYTES: usize = PAGE_SIZE as usize;
/// A page-sized buffer.
pub type Page = [u8; PAGE_BYTES];

/// The largest paging file the bitmap covers: 65536 pages (256 MiB). Larger sizes are capped.
pub const MAX_PAGES: u64 = 1 << 16;
/// The bitmap's words.
pub const MAX_WORDS: usize = (MAX_PAGES as usize).div_ceil(64);
/// How many pages one [`PagingFile::extend`] adds: 1024 (4 MiB).
pub const EXTEND_PAGES: u64 = 1024;

/// The free space the paging file leaves the boot volume's other users, in bytes: the volume
/// keeps this much of its free space for the files written beside the paging file.
pub const FREE_SPACE_RESERVE_BYTES: u64 = 8 * 1024 * 1024;

/// The store's refusal of a paging-file operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoreError {
    /// The page read or write failed on the store.
    Io,
    /// The store has no room for the length asked (the volume is full).
    NoSpace,
}

/// The paging file's disk side: whole-page reads and writes at byte offsets, and setting the
/// file's length. The kernel's adapter wires this to the paging file on the boot volume (kept
/// across boots, or made empty by the boot that found none, which a first [`PageStore::set_len`]
/// then sizes); host tests drive it over a RAM disk.
pub trait PageStore {
    /// Read the page at byte `offset` into `page`.
    fn read_at(&mut self, offset: u64, page: &mut Page) -> Result<(), StoreError>;
    /// Write `page` at byte `offset`.
    fn write_at(&mut self, offset: u64, page: &Page) -> Result<(), StoreError>;
    /// Write `data` — whole pages, starting at byte `offset` — as one operation when the store
    /// can move them in a single run (a file layer does): the default writes page by page
    /// through [`Self::write_at`].
    fn write_at_many(&mut self, offset: u64, data: &[u8]) -> Result<(), StoreError> {
        assert!(
            !data.is_empty() && data.len().is_multiple_of(PAGE_BYTES),
            "whole pages"
        );
        for (index, page) in data.as_chunks::<PAGE_BYTES>().0.iter().enumerate() {
            self.write_at(offset + index as u64 * PAGE_BYTES as u64, page)?;
        }
        Ok(())
    }

    /// Read whole pages starting at byte `offset` into `data` as one operation when the store can
    /// move them in a single run (a file layer does): the default reads page by page through
    /// [`Self::read_at`].
    fn read_at_many(&mut self, offset: u64, data: &mut [u8]) -> Result<(), StoreError> {
        assert!(
            !data.is_empty() && data.len().is_multiple_of(PAGE_BYTES),
            "whole pages"
        );
        for (index, page) in data.as_chunks_mut::<PAGE_BYTES>().0.iter_mut().enumerate() {
            self.read_at(offset + index as u64 * PAGE_BYTES as u64, page)?;
        }
        Ok(())
    }

    /// Set the file's length to `len` bytes; a growth's contents are undefined (no slot is read
    /// before it is written).
    fn set_len(&mut self, len: u64) -> Result<(), StoreError>;
}

/// A store that may be missing (the system's slot before its file is made): every operation on
/// none fails.
impl<S: PageStore> PageStore for Option<S> {
    fn read_at(&mut self, offset: u64, page: &mut Page) -> Result<(), StoreError> {
        self.as_mut().ok_or(StoreError::Io)?.read_at(offset, page)
    }

    fn write_at(&mut self, offset: u64, page: &Page) -> Result<(), StoreError> {
        self.as_mut().ok_or(StoreError::Io)?.write_at(offset, page)
    }

    fn write_at_many(&mut self, offset: u64, data: &[u8]) -> Result<(), StoreError> {
        self.as_mut()
            .ok_or(StoreError::Io)?
            .write_at_many(offset, data)
    }

    fn read_at_many(&mut self, offset: u64, data: &mut [u8]) -> Result<(), StoreError> {
        self.as_mut()
            .ok_or(StoreError::Io)?
            .read_at_many(offset, data)
    }

    fn set_len(&mut self, len: u64) -> Result<(), StoreError> {
        self.as_mut().ok_or(StoreError::NoSpace)?.set_len(len)
    }
}

mod boot;
#[cfg(target_arch = "x86")]
mod open;
mod rules;
mod slots;
#[cfg(target_arch = "x86")]
mod store;
#[cfg(test)]
mod testkit;

#[cfg(target_arch = "x86")]
pub use boot::boot_start;
#[cfg(target_arch = "x86")]
pub use open::create;
#[cfg(target_arch = "x86")]
pub use rules::check_sizes;
// The target's store and boot use them; the host builds only the tests.
#[cfg_attr(not(target_arch = "x86"), allow(unused_imports))]
pub use slots::{FileIo, PagingFile};
#[cfg(target_arch = "x86")]
pub use store::{with_paging_file, PagingFileIo};
