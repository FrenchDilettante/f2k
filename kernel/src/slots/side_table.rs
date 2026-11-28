//! [`SideTable`]: records by another pool's index; [`Records`]: one read as a growable array.

use core::marker::PhantomData;
use core::ptr::NonNull;

use super::reserve::Reserve;
use super::{pages_of, ChunkDir, EmptyDir, Paged, Pages, Record, Unpublished, PAGE};
use crate::sync::field::field_ptr;

/// How many records of `T` a page holds in a side table: the `PER` of a [`SideTable`] whose chunk
/// is one page.
pub const fn entries_per_page<T>() -> usize {
    PAGE / core::mem::size_of::<Entry<T>>()
}

/// Why [`SideTable::ensure`] made no chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exhausted {
    /// No pages for the chunk or a directory page.
    NoPages,
    /// The index lies past the directory's capacity.
    Limit,
}

/// A side table's entry: its index ahead of its record, so an address leads back to its index.
#[repr(C)]
pub(super) struct Entry<T> {
    pub(super) index: u32,
    pub(super) value: T,
}

/// Records of `T` by index, `PER` to a chunk, with no allocation of their own: the same index as
/// another pool's (the dispatcher bodies, per-thread and per-process data).
pub struct SideTable<T: Record, const PER: usize, D: ChunkDir = Paged> {
    pub(super) chunks: D,
    _records: PhantomData<T>,
}

impl<T: Record, const PER: usize, D: EmptyDir> SideTable<T, PER, D> {
    /// An empty table holding its own directory: no chunk made, no page held.
    pub const fn new() -> Self {
        Self::on(D::EMPTY)
    }
}

impl<T: Record, const PER: usize, D: ChunkDir> SideTable<T, PER, D> {
    /// The pages one chunk takes.
    pub const CHUNK_PAGES: usize = {
        assert!(PER > 0 && core::mem::size_of::<T>() > 0);
        assert!(core::mem::align_of::<Entry<T>>() <= PAGE);
        pages_of::<Entry<T>>(PER)
    };
    /// Where a record lies in its entry.
    const VALUE: usize = core::mem::offset_of!(Entry<T>, value);

    /// An empty table on `chunks`, an empty directory: its own, or one kept apart for readers
    /// that resolve without the owner's lock ([`SideTable::address_in`]).
    pub const fn on(chunks: D) -> Self {
        let _ = Self::CHUNK_PAGES;
        SideTable {
            chunks,
            _records: PhantomData,
        }
    }

    /// Make the chunk holding `index` if it is not made, every record written fresh, with the
    /// directory pages it needs. Takes no lock: racing callers make one chunk and one page of
    /// each, the losers' pages given back. On failure the table is as it was.
    pub fn ensure(&self, index: u32, pages: &impl Pages) -> Result<(), Exhausted> {
        let chunk = index / PER as u32;
        if chunk >= D::CAPACITY {
            return Err(Exhausted::Limit);
        }
        if self.chunks.chunk(chunk).is_some() {
            return Ok(());
        }
        let at = pages.take(Self::CHUNK_PAGES).ok_or(Exhausted::NoPages)?;
        let entries = at.cast::<Entry<T>>().as_ptr();
        for offset in 0..PER {
            let entry = entries.wrapping_add(offset);
            let index = chunk * PER as u32 + offset as u32;
            // SAFETY: the pages hold PER entries, page-aligned, ours alone until published.
            unsafe { field_ptr!(entry, Entry<T>, index).write(index) };
            // SAFETY: as above; the record's address, valid for writes.
            unsafe { T::write_fresh(field_ptr!(entry, Entry<T>, value), index) };
        }
        let published = loop {
            let Some(directory) = Reserve::take_from(self.chunks.missing_pages(chunk), pages)
            else {
                break Err(Unpublished::NoPage);
            };
            // SAFETY: the chunk just taken from `pages` (which `release` is handed) and written
            // whole above, ours alone.
            let published = unsafe { self.chunks.publish(chunk, at, &directory) };
            directory.give_back(pages);
            // Racers only add pages, which never asks more of this publication, but for the
            // first: a tree made meanwhile where there was none may. Count again.
            if published != Err(Unpublished::NoPage) {
                break published;
            }
        };
        match published {
            Ok(()) => Ok(()),
            Err(unpublished) => {
                // SAFETY: just taken from `pages`, never published.
                unsafe { pages.give(at, Self::CHUNK_PAGES) };
                match unpublished {
                    Unpublished::Raced => Ok(()),
                    Unpublished::NoPage => Err(Exhausted::NoPages),
                    Unpublished::Capacity => Err(Exhausted::Limit),
                }
            }
        }
    }

    /// Record `index`'s address; none if its chunk is unmade. Takes no lock.
    #[inline(always)]
    pub fn address(&self, index: u32) -> Option<NonNull<T>> {
        Self::address_in(&self.chunks, index)
    }

    /// Give back every chunk made and the directory's pages: the table as [`SideTable::new`]
    /// left it.
    ///
    /// # Safety
    ///
    /// Nothing refers to its records any more (no address it handed out is used again), nothing
    /// resolves through it meanwhile, and every page was taken from `pages`.
    pub unsafe fn release(&mut self, pages: &impl Pages) {
        // SAFETY: the caller's contract.
        unsafe { self.chunks.release(Self::CHUNK_PAGES, pages) };
    }

    /// [`SideTable::address`] through `chunks`, the directory the table was built on
    /// ([`SideTable::on`]), for a reader that cannot borrow the table.
    #[inline(always)]
    pub fn address_in(chunks: &impl ChunkDir, index: u32) -> Option<NonNull<T>> {
        let base = chunks.chunk(index / PER as u32)?;
        let entry = base.cast::<Entry<T>>().as_ptr();
        let entry = entry.wrapping_add(index as usize % PER);
        // SAFETY: a field of an entry of a published chunk (PER of them), whose address is not
        // null, so neither is the field's.
        Some(unsafe { NonNull::new_unchecked(field_ptr!(entry, Entry<T>, value)) })
    }

    /// The index of the record at `at`: none for an address that is no record of the table.
    /// Reads the index its entry carries, then checks the table puts that record at `at`.
    ///
    /// # Safety
    ///
    /// The u32 where `at`'s entry index would be, [`SideTable::VALUE`] bytes before it, is
    /// readable through `at`: any address the table handed out, or one at least that far into an
    /// object `at` was derived from (not a reference to the record alone).
    pub unsafe fn index_at(&self, at: *const T) -> Option<u32> {
        // SAFETY: the caller's contract.
        unsafe { Self::index_at_in(&self.chunks, at) }
    }

    /// [`SideTable::index_at`] through `chunks`, as [`SideTable::address_in`].
    ///
    /// # Safety
    ///
    /// As [`SideTable::index_at`]'s.
    pub unsafe fn index_at_in(chunks: &impl ChunkDir, at: *const T) -> Option<u32> {
        let index = at.cast::<u8>().wrapping_sub(Self::VALUE).cast::<u32>();
        // SAFETY: the caller's contract; unaligned for an address that is no record's.
        let index = unsafe { index.read_unaligned() };
        let found = Self::address_in(chunks, index)?;
        (found.as_ptr().cast_const() == at).then_some(index)
    }

    /// Record `index`; none if its chunk is unmade.
    #[inline(always)]
    pub fn get(&self, index: u32) -> Option<&T> {
        // SAFETY: a published chunk's record, written whole before its publication.
        self.address(index).map(|at| unsafe { &*at.as_ptr() })
    }

    /// [`SideTable::get`], to change.
    #[inline(always)]
    pub fn get_mut(&mut self, index: u32) -> Option<&mut T> {
        // SAFETY: as in `get`; `&mut self` makes this the only reference.
        self.address(index).map(|at| unsafe { &mut *at.as_ptr() })
    }
}

impl<T: Record, const PER: usize, D: EmptyDir> Default for SideTable<T, PER, D> {
    fn default() -> Self {
        Self::new()
    }
}

/// A [`SideTable`] read as a growable array: records `0..len()` made, `len()` keeping its peak.
/// For an owner that hands out its own indices (the lowest unused, as a fixed array's) under its
/// own lock, and walks them all.
pub struct Records<T: Record, const PER: usize, D: ChunkDir = Paged> {
    table: SideTable<T, PER, D>,
    len: u32,
}

impl<T: Record, const PER: usize, D: EmptyDir> Records<T, PER, D> {
    /// No record made, no page held.
    pub const fn new() -> Self {
        Records {
            table: SideTable::new(),
            len: 0,
        }
    }
}

impl<T: Record, const PER: usize, D: ChunkDir> Records<T, PER, D> {
    /// One past the highest record made: every index below it is made.
    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// Whether no record is made.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Make records up to and including `index` (each fresh), with any page from `pages`. On
    /// failure the records made before stay, and `len()` covers only those.
    pub fn ensure(&mut self, index: u32, pages: &impl Pages) -> Result<(), Exhausted> {
        while self.len <= index {
            self.table.ensure(self.len, pages)?;
            // A chunk's records are all made with it.
            self.len = (self.len / PER as u32 + 1) * PER as u32;
        }
        Ok(())
    }

    /// Give back every record's chunk, `len()` zero again: [`SideTable::release`].
    ///
    /// # Safety
    ///
    /// As [`SideTable::release`]'s.
    pub unsafe fn release(&mut self, pages: &impl Pages) {
        // SAFETY: the caller's contract.
        unsafe { self.table.release(pages) };
        self.len = 0;
    }

    /// Record `index`, made; none past `len()`.
    pub fn get(&self, index: usize) -> Option<&T> {
        if index >= self.len() {
            return None;
        }
        self.table.get(index as u32)
    }

    /// [`Records::get`], to change.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index >= self.len() {
            return None;
        }
        self.table.get_mut(index as u32)
    }

    /// The address of record `index`; none past `len()`. Takes no lock: the records never move.
    pub fn address(&self, index: usize) -> Option<NonNull<T>> {
        if index >= self.len() {
            return None;
        }
        self.table.address(index as u32)
    }

    /// The records, lowest index first.
    pub fn iter(&self) -> impl Iterator<Item = &T> + '_ {
        (0..self.len()).map(move |index| &self[index])
    }

    /// The records, lowest index first, to change.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> + '_ {
        let len = self.len();
        let table = &self.table;
        // SAFETY: each made record once, and `&mut self` makes these the only references.
        (0..len).map(move |index| unsafe {
            &mut *table.address(index as u32).expect("a made record").as_ptr()
        })
    }
}

impl<T: Record, const PER: usize, D: EmptyDir> Default for Records<T, PER, D> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Record, const PER: usize, D: ChunkDir> core::ops::Index<usize> for Records<T, PER, D> {
    type Output = T;

    fn index(&self, index: usize) -> &T {
        self.get(index).expect("a made record")
    }
}

impl<T: Record, const PER: usize, D: ChunkDir> core::ops::IndexMut<usize> for Records<T, PER, D> {
    fn index_mut(&mut self, index: usize) -> &mut T {
        self.get_mut(index).expect("a made record")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::testkit::*;
    use crate::slots::*;

    /// `ensure` makes the chunk once; an un-ensured index has no record; racing ensures make one
    /// chunk, the losers' pages given back.
    #[test]
    fn side_table_ensure() {
        let pages = HostPages::new();
        let mut t = boxed(SideTable::<Rec, 4, Inline<8>>::new());
        assert!(t.get(5).is_none());
        t.ensure(5, &pages).unwrap();
        t.ensure(6, &pages).unwrap();
        assert_eq!(pages.held(), 1);
        assert_eq!(t.get(5).unwrap().index, 5);
        assert!(t.get(3).is_none() && t.get(9).is_none());
        t.get_mut(4).unwrap().value = 9;
        assert_eq!(t.get(4).unwrap().value, 9);
        assert_eq!(t.ensure(32, &pages), Err(Exhausted::Limit));
        pages.set_budget(0);
        assert_eq!(t.ensure(9, &pages), Err(Exhausted::NoPages));
        assert!(t.get(9).is_none());
    }

    /// Records read as a growable array: made a chunk at a time up to an index, indexed and
    /// walked below `len()`, nothing past it; a refused growth keeps what was made.
    #[test]
    fn records_grow_as_an_array() {
        let pages = HostPages::new();
        let mut r = boxed(Records::<Rec, 4>::new());
        assert!(r.is_empty() && r.get(0).is_none());
        r.ensure(5, &pages).unwrap();
        assert_eq!(r.len(), 8);
        r[6].value = 3;
        assert_eq!(r.get(6).map(|rec| rec.value), Some(3));
        assert!(r.get(8).is_none());
        assert_eq!(r.iter().map(|rec| rec.index).sum::<u32>(), (0..8).sum());
        for rec in r.iter_mut() {
            rec.value = 1;
        }
        assert!(r.iter().all(|rec| rec.value == 1));
        pages.set_budget(0);
        assert_eq!(r.ensure(20, &pages), Err(Exhausted::NoPages));
        assert_eq!(r.len(), 8);
        // Released: every page back, nothing made, and made again fresh.
        let held = pages.held();
        assert!(held > 0);
        // SAFETY: no address of the records is kept, and their pages are `pages`'.
        unsafe { r.release(&pages) };
        assert_eq!((pages.held(), r.len()), (0, 0));
        assert!(r.get(0).is_none());
        pages.set_budget(usize::MAX);
        r.ensure(1, &pages).unwrap();
        assert_eq!(r[1].value, 0, "fresh");
    }

    #[test]
    fn side_table_ensure_races_make_one_chunk() {
        let pages = HostPages::new();
        let t = SideTable::<Rec, 4, Inline<8>>::new();
        std::thread::scope(|scope| {
            for i in 0..8 {
                let (t, pages) = (&t, &pages);
                scope.spawn(move || t.ensure(20 + i % 4, pages).unwrap());
            }
        });
        assert_eq!(pages.held(), 1);
        assert_eq!(t.get(22).unwrap().index, 22);
    }
}
