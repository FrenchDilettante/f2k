//! Slot pools: the one shape for the kernel's tables of records named by an index, an id or a
//! handle.
//!
//! - [`Slots`] allocates and frees slots, each with a uniqueness count, and finds a live slot by
//!   its id or handle, refusing a stale or forged one.
//! - [`SideTable`] holds records by index only, allocating none of its own: the same index as
//!   another pool's.
//!
//! Storage is chunks of whole pages ([`Pages`]: the nonpaged pool on target), found through a
//! chunk directory ([`ChunkDir`]): [`Paged`], a tree of pages that deepens as chunks are added, or
//! [`Inline`], a fixed array. A chunk is never moved and never given back while its pool lives
//! (except by [`Slots::reset`]), so a record's address is stable and `&'static T` into a pool in a
//! static stays memory-safe; a freed slot's record is the next object's, so it stays logically
//! safe only behind a counted reference or an id its lookup checks.
//!
//! How an id or handle carries a slot is the pool's [`Codec`], which also sets the index ceiling
//! (a representation limit: memory runs out first), the reuse order and the uniqueness range.
//! Every codec shares the uniqueness rule: a fresh slot's count is 1; freeing moves it on, from
//! the codec's highest back to 1, so it is never 0 nor a wildcard.
//!
//! A pool takes no lock: its owner's lock gives the `&mut self` every change needs. Only chunk and
//! directory-page publication is atomic (Release stores, Acquire loads), so resolving an address
//! takes no lock. A reader without the owner's lock, which cannot borrow the pool, resolves
//! through a directory kept apart from it ([`Slots::on`] with a `&'static Paged`):
//! [`Slots::address_in`], [`SideTable::address_in`], [`SideTable::index_at_in`].

// Only the process records (a `SideTable`), win32k's menus, menu items, accelerator tables and
// sent messages, and ob's non-dispatcher kinds, image segments and names (`Slots`) have moved onto
// these types; the rest waits for its consumers.
#![allow(dead_code)]

mod codecs;
mod dir;
mod kernel_pages;
mod paged;
mod pool;
mod reserve;
mod side_table;
#[cfg(test)]
mod testkit;

use core::ptr::NonNull;

#[cfg(test)]
pub use codecs::GDI_STOCK;
pub use codecs::{ClientId, GdiHandle, Id, KernelId, LowestFirst, NtHandle, UserHandle};
pub use dir::{ChunkDir, EmptyDir, Inline};
#[cfg(not(target_arch = "x86"))]
pub use kernel_pages::HostPages;
pub use kernel_pages::KERNEL_PAGES;
#[cfg(target_arch = "x86")]
pub use kernel_pages::{chunk_frames, NonpagedPages};
// `FANOUT` and `Refused` are named by no caller yet: kept on the module's public paths.
#[allow(unused_imports)]
pub use paged::{Paged, FANOUT};
#[allow(unused_imports)]
pub use pool::{next_uniq, per_page, Chunk, Refused, Slots};
pub use side_table::{entries_per_page, Exhausted, Records, SideTable};

/// The size of a page, the unit chunks are made of.
pub const PAGE: usize = 4096;

/// Where chunks come from: the nonpaged pool on target ([`NonpagedPages`]), the host allocator in
/// tests.
pub trait Pages {
    /// `pages` whole zeroed pages, page-aligned and mapped in every address space; none when
    /// exhausted.
    fn take(&self, pages: usize) -> Option<NonNull<u8>>;

    /// Give back what [`Pages::take`] handed out.
    ///
    /// # Safety
    ///
    /// `at` and `pages` are one earlier `take`'s, not given back since, and nothing refers to
    /// those pages any more.
    unsafe fn give(&self, at: NonNull<u8>, pages: usize);
}

/// A record a pool holds: written in place when its chunk is made, renewed by its owner when its
/// slot is allocated, never dropped (its owner tears down what it holds before the free).
///
/// # Safety
///
/// [`Record::write_fresh`] leaves a whole, valid `Self` at `at`.
pub unsafe trait Record {
    /// Write a fresh record for slot `index` at `at`, field by field when it is large (a record
    /// passed by value would cross the stack).
    ///
    /// # Safety
    ///
    /// `at` is valid for writes and aligned; its zeroed contents are overwritten, not dropped.
    unsafe fn write_fresh(at: *mut Self, index: u32);
}

/// Which freed slot the next allocation of a lane takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reuse {
    /// The one freed last: Windows 2000's order for NT, USER and GDI handles and client ids.
    Lifo,
    /// The one freed first: for kernel-internal ids, so a stale id aliases a new object only
    /// after every free slot has gone round its uniqueness range.
    Fifo,
    /// The lowest freed index, as the window manager's former fixed arrays took (some walks
    /// follow that order). Freeing walks the free list to keep it sorted.
    Lowest,
}

/// The uniqueness an id or handle asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// Exactly the slot's count.
    Exact(u16),
    /// Whatever the slot holds now (a wildcard, or a format that carries no uniqueness).
    Any,
}

/// How ids or handles carry a slot's index and its uniqueness.
///
/// A lane is a residue of the index modulo [`Codec::LANES`]: each has its own free list and its
/// own cursor over the slots never used.
pub trait Codec {
    type Id: Copy + Eq;
    /// The lanes (USER: 2, even for windows and odd for the rest; every other codec 1).
    const LANES: usize;
    /// Indices below this are never handed out (handle 0; the client ids 0, 4 and 8).
    const RESERVED_LOW: u32;
    /// The highest index the encoding can carry: a representation limit ([`Full::Limit`]).
    const MAX_INDEX: u32;
    /// The highest uniqueness count; the one after it is 1. Never 0, never a wildcard.
    const MAX_UNIQ: u16;
    const REUSE: Reuse;
    fn encode(index: u32, uniq: u16) -> Self::Id;
    /// The index and uniqueness `id` names; none for a value the format cannot carry.
    fn decode(id: Self::Id) -> Option<(u32, Match)>;
}

/// Why a pool handed out no slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Full {
    /// The next slot lies in a chunk not made yet ([`Slots::allocate`]), or its making found no
    /// pages ([`Slots::grow`]): the pool is unchanged. Out of memory, to the owner.
    NoChunk,
    /// The next slot lies past the codec's [`Codec::MAX_INDEX`] or the directory's capacity.
    Limit,
}

/// Why a chunk was not published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unpublished {
    /// Another chunk was published there first; the caller gives its own back.
    Raced,
    /// The directory could not make a page of its own.
    NoPage,
    /// The chunk number lies past the directory's capacity.
    Capacity,
}

/// The pages a chunk of `count` items of `T` takes, a whole number.
const fn pages_of<T>(count: usize) -> usize {
    (count * core::mem::size_of::<T>()).div_ceil(PAGE)
}
