//! The registry's storage, as Windows 2000 keeps its hives in pool memory: chunks of the nonpaged
//! pool cut into blocks for names, classes and small data, and pages of its own for a large value's
//! data (see the module notes).

use core::alloc::Layout;
use core::ptr::NonNull;

use super::registry::{Need, Registry};
use crate::mem::heap::KernelHeap;
use crate::mem::paging::PAGE_SIZE;
use crate::mem::pool::pages_for;
use crate::status::*;

/// A chunk of the storage, in bytes: the longest name (32 KiB) and the largest small data fit, so a
/// fresh chunk holds what any one store puts in chunks.
pub const CHUNK: usize = 64 * 1024;

/// The largest data a chunk holds; larger data takes pages of its own.
pub const SMALL_DATA: usize = 16 * 1024;

/// The largest value's data, in bytes: 1 MiB (see the module notes).
pub const MAX_VALUE_DATA: usize = 1024 * 1024;

/// The most pages the storage holds: 4 MiB.
pub const QUOTA_PAGES: usize = 1024;

/// The quota's last pages, which large data never takes: four chunks.
pub const RESERVE_PAGES: usize = 4 * CHUNK_PAGES;

/// A chunk's pages.
pub(super) const CHUNK_PAGES: usize = CHUNK / PAGE_SIZE as usize;

/// How many chunks the storage can hold: the quota's worth.
pub(super) const CHUNKS: usize = QUOTA_PAGES / CHUNK_PAGES;

/// How many large values' data the storage can hold: the quota's worth at five pages each (the
/// smallest large data), so the quota runs out first.
pub(super) const LARGE: usize = QUOTA_PAGES / (SMALL_DATA / PAGE_SIZE as usize + 1);

/// Pages of the nonpaged pool: a chunk of the storage, a large value's data, or what a service
/// stages. Dropping them gives them back to the pool: only outside the registry's steps.
#[cfg(target_arch = "x86")]
pub use crate::mem::pool::Block as Pages;

/// Pages of the nonpaged pool (see the target's): on the host, a buffer of the heap's, 8-aligned
/// as a heap's pool must be.
#[cfg(not(target_arch = "x86"))]
pub struct Pages {
    words: std::boxed::Box<[u64]>,
    len: usize,
}

#[cfg(not(target_arch = "x86"))]
impl AsRef<[u8]> for Pages {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: the words' bytes, `len` of them at most (the words are rounded up to it).
        unsafe { core::slice::from_raw_parts(self.words.as_ptr().cast(), self.len) }
    }
}

#[cfg(not(target_arch = "x86"))]
impl AsMut<[u8]> for Pages {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `as_ref`; the exclusive borrow makes this the only reference.
        unsafe { core::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast(), self.len) }
    }
}

/// Fresh zeroed pages for `bytes` bytes (at least one): none when the pool has no room.
pub fn allocate(bytes: usize) -> Option<Pages> {
    #[cfg(target_arch = "x86")]
    {
        crate::mem::pool::allocate(bytes)
    }
    #[cfg(not(target_arch = "x86"))]
    {
        let words = std::vec![0u64; bytes.max(1).div_ceil(8)].into_boxed_slice();
        Some(Pages { words, len: bytes })
    }
}

/// `pages`' bytes as UTF-16 units (pages start on a page, so aligned for them): a name a service
/// staged.
pub fn units(pages: &Pages) -> &[u16] {
    let bytes = pages.as_ref();
    // SAFETY: the pages' bytes, aligned for units (a pool block starts on a page, a host one on 8
    // bytes), `len / 2` units of them; the borrow of `pages` keeps them.
    unsafe { core::slice::from_raw_parts(bytes.as_ptr().cast(), bytes.len() / 2) }
}

/// `pages`, kept for the kernel's life: their bytes, which nothing gives back.
fn keep(pages: Pages) -> &'static mut [u8] {
    #[cfg(target_arch = "x86")]
    {
        let len = pages.as_ref().len();
        let at = pages.virtual_address() as *mut u8;
        core::mem::forget(pages);
        // SAFETY: the block's pages, mapped in every address space; forgotten, the block never
        // unmaps them, and nothing else names them.
        unsafe { core::slice::from_raw_parts_mut(at, len) }
    }
    #[cfg(not(target_arch = "x86"))]
    {
        let len = pages.len;
        let words = std::boxed::Box::leak(pages.words);
        // SAFETY: the leaked words' bytes, `len` of them at most.
        unsafe { core::slice::from_raw_parts_mut(words.as_mut_ptr().cast(), len) }
    }
}

/// Where a blob lives: a chunk, or a large value's pages (by their slot).
#[derive(Clone, Copy)]
pub(super) enum Home {
    Chunk(u8),
    Large(u16),
}

/// A block of the storage (none for an empty one): a name, a class or a value's data. The registry
/// reads a live one's bytes through itself ([`Registry::bytes`]), borrowed no longer than it is. A
/// large value's data is named by its slot alone, its bytes in the pages the slot holds.
#[derive(Clone, Copy)]
pub(super) struct Blob {
    /// A chunk's block's first byte; none for an empty blob or a large value's data.
    pub(super) at: Option<NonNull<u8>>,
    pub(super) bytes: u32,
    pub(super) home: Home,
}

impl Blob {
    pub(super) const EMPTY: Blob = Blob {
        at: None,
        bytes: 0,
        home: Home::Chunk(0),
    };

    /// A chunk's block's first byte; for an empty blob a dangling one, never read (the slices
    /// made of it are empty), aligned as a storage block is.
    pub(super) fn start(self) -> *mut u8 {
        self.at
            .unwrap_or(NonNull::<u64>::dangling().cast())
            .as_ptr()
    }
}

/// A large value's data: its pages, and whether a value holds them still. Pages no value holds
/// wait for [`Registry::take_released`].
pub(super) struct Large {
    pub(super) pages: Option<Pages>,
    pub(super) held: bool,
}

impl Large {
    pub(super) const NONE: Large = Large {
        pages: None,
        held: false,
    };
}

impl Registry {
    /// Take `chunk`, [`CHUNK`] bytes of fresh pages, into the storage for the kernel's life;
    /// handed back when the quota has no room for it.
    ///
    /// # Panics
    ///
    /// `chunk` is not [`CHUNK`] bytes.
    pub fn add_chunk(&mut self, chunk: Pages) -> Result<(), Pages> {
        assert_eq!(chunk.as_ref().len(), CHUNK, "a chunk's size");
        let slot = self.chunks.iter().position(Option::is_none);
        let Some(slot) = slot.filter(|_| self.pages + CHUNK_PAGES <= QUOTA_PAGES) else {
            return Err(chunk);
        };
        self.chunks[slot] = Some(KernelHeap::new(keep(chunk)));
        self.pages += CHUNK_PAGES;
        Ok(())
    }

    /// Pages a large value's data held and let go since (the value deleted, or set anew), for the
    /// caller to give back to the pool outside the step; none when none wait.
    pub fn take_released(&mut self) -> Option<Pages> {
        let slot = self
            .large
            .iter_mut()
            .find(|slot| !slot.held && slot.pages.is_some())?;
        let pages = slot.pages.take()?;
        self.pages -= pages_for(pages.as_ref().len());
        Some(pages)
    }

    /// The pages the storage holds: its chunks', and its large data's (until they are taken back,
    /// [`Registry::take_released`]).
    pub fn pages(&self) -> usize {
        self.pages
    }

    /// The bytes of `blob`, one of this registry's live blocks.
    pub(super) fn bytes(&self, blob: Blob) -> &[u8] {
        if let Home::Large(slot) = blob.home {
            let pages = self.large[slot as usize].pages.as_ref();
            return &pages.expect("a large value's pages").as_ref()[..blob.bytes as usize];
        }
        // SAFETY: a live block of this registry's chunks, `bytes` bytes long (or an empty slice):
        // the registry owns the storage, and its blocks change only through `&mut self`, so
        // they hold still for the borrow of `self` the slice keeps.
        unsafe { core::slice::from_raw_parts(blob.start(), blob.bytes as usize) }
    }

    /// The units of `blob`, one of this registry's live blocks of a chunk holding a name or a
    /// class.
    pub(super) fn units(&self, blob: Blob) -> &[u16] {
        // SAFETY: as in `bytes`; a chunk's block is 8-aligned, so aligned for units, and holds
        // `bytes / 2` of them.
        unsafe { core::slice::from_raw_parts(blob.start().cast(), blob.bytes as usize / 2) }
    }

    /// A fresh block of `bytes` bytes in a chunk (none for none): STATUS_INSUFFICIENT_RESOURCES
    /// when no chunk has room, noting whether the quota has room for another
    /// ([`Registry::needs_chunk`]).
    pub(super) fn reserve(&mut self, bytes: usize) -> Result<Blob, NtStatus> {
        self.need = None;
        if bytes == 0 {
            return Ok(Blob::EMPTY);
        }
        let layout =
            Layout::from_size_align(bytes, 8).map_err(|_| STATUS_INSUFFICIENT_RESOURCES)?;
        for (index, chunk) in self.chunks.iter_mut().enumerate() {
            if let Some(at) = chunk.as_mut().and_then(|heap| heap.alloc(layout)) {
                return Ok(Blob {
                    at: Some(at),
                    bytes: bytes as u32,
                    home: Home::Chunk(index as u8),
                });
            }
        }
        if self.chunks.iter().any(Option::is_none) && self.pages + CHUNK_PAGES <= QUOTA_PAGES {
            self.need = Some(Need::Storage);
        }
        Err(STATUS_INSUFFICIENT_RESOURCES)
    }

    /// The bytes of `blob`, a fresh block of a chunk's, to fill.
    pub(super) fn fill(&mut self, blob: Blob) -> &mut [u8] {
        // SAFETY: a live block of this registry's, `bytes` bytes long (or an empty slice), that no
        // record names yet: the exclusive borrow of `self` makes this the only reference to it.
        unsafe { core::slice::from_raw_parts_mut(blob.start(), blob.bytes as usize) }
    }

    /// `bytes` copied into a fresh block of a chunk's (see [`Registry::reserve`]).
    pub(super) fn store(&mut self, bytes: &[u8]) -> Result<Blob, NtStatus> {
        let blob = self.reserve(bytes.len())?;
        self.fill(blob).copy_from_slice(bytes);
        Ok(blob)
    }

    /// `units` copied into a fresh block of a chunk's (see [`Registry::reserve`]).
    pub(super) fn store_units(&mut self, units: &[u16]) -> Result<Blob, NtStatus> {
        let blob = self.reserve(2 * units.len())?;
        put_units(self.fill(blob), units);
        Ok(blob)
    }

    /// Give a block back: to its chunk, or a large value's pages for [`Registry::take_released`].
    pub(super) fn free(&mut self, blob: Blob) {
        match (blob.home, blob.at) {
            (Home::Chunk(index), Some(at)) => {
                let chunk = self.chunks[index as usize].as_mut();
                // SAFETY: a block of the chunk's (`reserve` made the blob), given back once.
                unsafe { chunk.expect("a chunk the registry holds").dealloc(at) }
            }
            (Home::Chunk(_), None) => {}
            (Home::Large(slot), _) => self.large[slot as usize].held = false,
        }
    }
}

/// `units` as their little-endian bytes into `out` (twice their length).
pub fn put_units(out: &mut [u8], units: &[u16]) {
    for (pair, &unit) in out.as_chunks_mut::<2>().0.iter_mut().zip(units) {
        pair.copy_from_slice(&unit.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    //! The storage: small data in the chunks, large data on pages of its own, the quota and its
    //! reserve.

    use rtl::testing::wide;

    use super::super::testkit::*;
    use super::*;

    /// Small data lives in a chunk; larger data on pages of its own, which go back once no value
    /// holds them.
    #[test]
    fn large_data_has_pages_of_its_own_until_let_go() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let before = r.pages();
        r.set_value(user, &wide("small"), 3, &mut data(&[1; SMALL_DATA]), 0)
            .unwrap();
        assert_eq!(r.pages(), before, "in the chunk");
        let large: Vec<u8> = (0..=SMALL_DATA).map(|i| i as u8).collect();
        r.set_value(user, &wide("large"), 3, &mut data(&large), 0)
            .unwrap();
        assert_eq!(r.pages(), before + 5);
        assert_eq!(
            r.query_value(user, &wide("LARGE")).unwrap().data,
            &large[..]
        );
        assert!(r.take_released().is_none());
        // Set anew, small: its pages are let go.
        r.set_value(user, &wide("large"), 3, &mut data(&[1]), 1)
            .unwrap();
        assert_eq!(r.take_released().unwrap().as_ref().len(), large.len());
        assert!(r.take_released().is_none());
        assert_eq!(r.pages(), before);
        // Deleted with its key, and with the value alone.
        let (k, _) = r.create(user, &wide("k"), &[], false, 0).unwrap();
        r.set_value(k, &wide("x"), 3, &mut data(&large), 0).unwrap();
        r.set_value(k, &wide("y"), 3, &mut data(&large), 0).unwrap();
        r.delete_value(k, &wide("y"), 0).unwrap();
        assert!(r.take_released().is_some());
        r.delete(k, 0).unwrap();
        assert!(r.take_released().is_some());
        assert_eq!(r.pages(), before);
        assert!(r.audit());
    }

    /// A store finding no room in the chunks asks for one, and takes it.
    #[test]
    fn a_store_with_no_room_asks_for_a_chunk() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let mut n = 0;
        let refused = loop {
            let name = wide(&n.to_string());
            match r.set_value(user, &name, 3, &mut data(&[0; SMALL_DATA]), 0) {
                Ok(()) => n += 1,
                Err(status) => break status,
            }
        };
        assert_eq!(refused, STATUS_INSUFFICIENT_RESOURCES);
        assert_eq!(r.need(), Some(Need::Storage));
        assert_eq!(r.need(), None, "asking clears it");
        assert!(r.add_chunk(allocate(CHUNK).unwrap()).is_ok());
        r.set_value(
            user,
            &wide(&n.to_string()),
            3,
            &mut data(&[0; SMALL_DATA]),
            0,
        )
        .unwrap();
        assert!(r.audit());
    }

    /// One caller filling the registry with large values leaves the reserve to every other: a
    /// key, small values. The chunks themselves stop at the quota.
    #[test]
    fn one_caller_filling_the_registry_leaves_room_for_another() {
        let r = registry();
        let user = r.open(r.root(), &wide("USER\\jeb")).unwrap();
        let (hog, _) = r.create(user, &wide("hog"), &[], false, 0).unwrap();
        let fill = |r: &mut Registry, size: usize| {
            let mut count = 0;
            loop {
                let name = wide(&format!("{size}-{count}"));
                let mut big = data(&vec![0xAB; size]);
                match storing(r, |r| r.set_value(hog, &name, 3, &mut big, 0)) {
                    Ok(()) => count += 1,
                    Err(status) => {
                        assert_eq!(status, STATUS_INSUFFICIENT_RESOURCES);
                        return count;
                    }
                }
            }
        };
        assert_eq!(fill(r, MAX_VALUE_DATA), 3, "4 MiB less the reserve");
        fill(r, SMALL_DATA + 1);
        assert!(r.pages() > QUOTA_PAGES - RESERVE_PAGES - 5);
        // Another caller: a key and small values, past what the chunk held already.
        let (other, created) =
            storing(r, |r| r.create(user, &wide("other"), &[], false, 0)).unwrap();
        assert!(created);
        let held = r.pages();
        for n in 0..8 {
            let name = wide(&n.to_string());
            storing(r, |r| {
                r.set_value(other, &name, 3, &mut data(&[1; SMALL_DATA]), 0)
            })
            .unwrap();
        }
        assert!(r.pages() > held, "new chunks, from the reserve");
        // Small values fill the rest; the chunks stop at the quota.
        let mut n = 8;
        let refused = loop {
            let name = wide(&n.to_string());
            match storing(r, |r| {
                r.set_value(other, &name, 3, &mut data(&[1; SMALL_DATA]), 0)
            }) {
                Ok(()) => n += 1,
                Err(status) => break status,
            }
        };
        assert_eq!(refused, STATUS_INSUFFICIENT_RESOURCES);
        assert!(r.pages() <= QUOTA_PAGES);
        assert_eq!(r.need(), None, "no room for another chunk");
        assert!(r.audit());
    }
}
