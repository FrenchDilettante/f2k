//! The paging file's slots: the file over its store ([`PagingFile`]), the in-memory bitmap of the
//! slots it has handed out, its growth in [`EXTEND_PAGES`] chunks, and the page-level I/O at each
//! slot's byte offset; [`FileIo`], the file as the page-out slice's [`PagingIo`].

use super::{Page, PageStore, StoreError, EXTEND_PAGES, MAX_PAGES, MAX_WORDS, PAGE_BYTES};
use crate::mem::pageout::{PageIoError, PagingIo, SlotId, INVALID_SLOT};

/// The paging file: a store plus the in-memory bitmap of allocated slots.
pub struct PagingFile<S> {
    store: S,
    /// Slot bitmap: bit `s` set means slot `s` is taken. Bits at or beyond `pages` are kept set,
    /// so a clear bit always names a slot inside the file; bit 0 stays set (the reserved slot).
    bitmap: [u64; MAX_WORDS],
    /// The file's length in pages; the slots are `0..pages`.
    pages: u64,
    /// The length the file may grow to, in pages (NtCreatePagingFile's MaximumSize; the bitmap's
    /// [`MAX_PAGES`] when none was given).
    maximum: u64,
    /// How many slots are allocated.
    used: u64,
    /// The lowest slot that may be free; every slot below it is taken.
    next: u64,
}

/// Clear bitmap bits `[start, end)`, never slot 0 (it stays reserved).
fn clear_bits(bitmap: &mut [u64], start: u64, end: u64) {
    for slot in start.max(1)..end {
        bitmap[(slot / 64) as usize] &= !(1u64 << (slot % 64));
    }
}

impl<S> PagingFile<S> {
    /// A file of no pages over `store`, which hands out nothing and cannot grow: the system's slot
    /// before its file is made ([`Self::reset`]).
    pub const fn empty(store: S) -> PagingFile<S> {
        PagingFile {
            store,
            bitmap: [u64::MAX; MAX_WORDS],
            pages: 0,
            maximum: 0,
            used: 0,
            next: 1,
        }
    }
}

impl<S: PageStore> PagingFile<S> {
    /// Create the paging file fresh at `size` bytes (rounded up to whole pages, capped at
    /// [`MAX_PAGES`]): the store is asked to make the file that long, and slots `1..pages` start
    /// free. The store's refusal comes back as the error.
    pub fn create(mut store: S, size: u64) -> Result<PagingFile<S>, StoreError> {
        let pages = Self::pages_for(size);
        store.set_len(pages * PAGE_BYTES as u64)?;
        Ok(Self::with_pages(store, pages))
    }

    /// Take over the paging file an earlier boot (or setup) left, `current` bytes long, at `size`
    /// bytes (rounded and capped as [`Self::create`]'s): the store is asked for the new length only
    /// when it differs — a longer file is cut back, a shorter one grown — and nothing is written
    /// otherwise, the old contents being never read before they are written. Every slot but the
    /// reserved one starts free. The store's refusal comes back as the error.
    pub fn reuse(mut store: S, current: u64, size: u64) -> Result<PagingFile<S>, StoreError> {
        let pages = Self::pages_for(size);
        if current != pages * PAGE_BYTES as u64 {
            store.set_len(pages * PAGE_BYTES as u64)?;
        }
        Ok(Self::with_pages(store, pages))
    }

    /// `size` bytes in whole pages, capped at [`MAX_PAGES`].
    fn pages_for(size: u64) -> u64 {
        size.div_ceil(PAGE_BYTES as u64).min(MAX_PAGES)
    }

    /// The file over a store already `pages` long: slots `1..pages` free, slot 0 reserved.
    fn with_pages(store: S, pages: u64) -> PagingFile<S> {
        let mut bitmap = [u64::MAX; MAX_WORDS];
        // Every bit starts set; the file's own slots come out free, slot 0 staying reserved.
        clear_bits(&mut bitmap, 1, pages);
        PagingFile {
            store,
            bitmap,
            pages,
            maximum: MAX_PAGES,
            used: 0,
            next: 1,
        }
    }

    /// Let the file grow to `pages` pages at most (its maximum size; capped at the bitmap's
    /// [`MAX_PAGES`], and never below the file's length).
    pub fn set_maximum(&mut self, pages: u64) {
        self.maximum = pages.clamp(self.pages, MAX_PAGES);
    }

    /// Take over `store`'s file, `current` bytes long, at `size` bytes, as [`Self::reuse`] does,
    /// in place: the file is made where it lives (the system's slot), its 8 KiB bitmap never moved
    /// through a stack (a system service's is small). Every slot but the reserved one starts free
    /// and the maximum is the bitmap's. On the store's refusal the file has no pages and the
    /// caller takes its store back.
    pub fn reset(&mut self, store: S, current: u64, size: u64) -> Result<(), StoreError> {
        let pages = Self::pages_for(size);
        self.store = store;
        self.bitmap.fill(u64::MAX);
        (self.pages, self.maximum, self.used, self.next) = (0, 0, 0, 1);
        if current != pages * PAGE_BYTES as u64 {
            self.store.set_len(pages * PAGE_BYTES as u64)?;
        }
        clear_bits(&mut self.bitmap, 1, pages);
        (self.pages, self.maximum) = (pages, MAX_PAGES);
        Ok(())
    }

    /// The length the file may grow to, in pages.
    pub fn maximum(&self) -> u64 {
        self.maximum
    }

    /// The file's length in pages: its size in pages for the commit limit.
    pub fn pages(&self) -> u64 {
        self.pages
    }

    /// The file's size in bytes.
    pub fn size_bytes(&self) -> u64 {
        self.pages * PAGE_BYTES as u64
    }

    /// How many slots the file can hand out: `pages - 1`, slot 0 being reserved.
    pub fn capacity(&self) -> u64 {
        self.pages.saturating_sub(1)
    }

    /// How many slots are allocated now.
    pub fn used(&self) -> u64 {
        self.used
    }

    /// How many slots are still free.
    pub fn free_slots(&self) -> u64 {
        self.capacity() - self.used
    }

    /// Whether slot `slot` is taken (slot 0 always reads as taken: it is reserved).
    pub fn is_allocated(&self, slot: u64) -> bool {
        slot < self.pages && self.bitmap[(slot / 64) as usize] & (1 << (slot % 64)) != 0
    }

    /// The store behind the file.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// The store behind the file, mutable.
    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    /// Take the lowest free slot: its index. None when every slot is taken.
    pub fn allocate_slot(&mut self) -> Option<u64> {
        let words = self.words();
        let mut word = (self.next / 64) as usize;
        while word < words {
            let bits = self.bitmap[word];
            if bits != u64::MAX {
                let bit = (!bits).trailing_zeros() as u64;
                let slot = word as u64 * 64 + bit;
                debug_assert!(slot < self.pages, "a clear bit always lies inside the file");
                self.bitmap[word] |= 1 << bit;
                self.used += 1;
                self.next = slot + 1;
                return Some(slot);
            }
            word += 1;
        }
        None
    }

    /// Take a run of `count` contiguous free slots, for one multi-page transfer: the run's
    /// first slot, or none when the file holds no run that long (grow it first with
    /// [`Self::extend`], whose fresh chunk is one long run).
    pub fn allocate_slots(&mut self, count: u64) -> Option<u64> {
        assert!(count >= 1, "a run of slots is at least one");
        let mut run_start = 0u64;
        let mut run = 0u64;
        for slot in 1..self.pages {
            if self.is_allocated(slot) {
                run = 0;
                continue;
            }
            if run == 0 {
                run_start = slot;
            }
            run += 1;
            if run == count {
                for taken in run_start..run_start + count {
                    self.bitmap[(taken / 64) as usize] |= 1 << (taken % 64);
                }
                self.used += count;
                self.next = run_start + count;
                return Some(run_start);
            }
        }
        None
    }

    /// Write `data` — whole pages — into the run of allocated slots starting at `first`, as one
    /// store operation at the run's first offset.
    ///
    /// # Panics
    /// `data` is empty or not whole pages, or one of the run's slots is not allocated.
    pub fn write_pages(&mut self, first: u64, data: &[u8]) -> Result<(), StoreError> {
        assert!(
            !data.is_empty() && data.len().is_multiple_of(PAGE_BYTES),
            "a multi-page write moves whole pages"
        );
        for index in 0..(data.len() / PAGE_BYTES) as u64 {
            assert!(
                self.is_allocated(first + index),
                "slot {} of the run is not allocated",
                first + index
            );
        }
        self.store.write_at_many(first * PAGE_BYTES as u64, data)
    }

    /// Read the run of allocated slots starting at `first` into `data` — whole pages — as one
    /// store operation at the run's first offset (a clustered page-in).
    ///
    /// # Panics
    /// `data` is empty or not whole pages, or one of the run's slots is not allocated.
    pub fn read_pages(&mut self, first: u64, data: &mut [u8]) -> Result<(), StoreError> {
        assert!(
            !data.is_empty() && data.len().is_multiple_of(PAGE_BYTES),
            "a multi-page read moves whole pages"
        );
        for index in 0..(data.len() / PAGE_BYTES) as u64 {
            assert!(
                self.is_allocated(first + index),
                "slot {} of the run is not allocated",
                first + index
            );
        }
        self.store.read_at_many(first * PAGE_BYTES as u64, data)
    }

    /// Give slot `slot` back.
    ///
    /// # Panics
    ///
    /// `slot` is not an allocated slot (0, past the file's end, free, or a double free).
    pub fn free_slot(&mut self, slot: u64) {
        assert!(
            slot >= 1 && self.is_allocated(slot),
            "free of paging-file slot {slot} that is not allocated"
        );
        let word = (slot / 64) as usize;
        self.bitmap[word] &= !(1 << (slot % 64));
        self.used -= 1;
        if slot < self.next {
            self.next = slot;
        }
    }

    /// Grow the file by [`EXTEND_PAGES`] pages (up to its maximum, [`Self::maximum`]): the store is
    /// asked for the new length first, then the new slots join the bitmap as free. Returns the
    /// file's new length in pages, or the store's refusal — the file is then unchanged.
    pub fn extend(&mut self) -> Result<u64, StoreError> {
        let grow = EXTEND_PAGES.min(self.maximum.saturating_sub(self.pages));
        if grow == 0 {
            return Err(StoreError::NoSpace);
        }
        let pages = self.pages + grow;
        self.store.set_len(pages * PAGE_BYTES as u64)?;
        clear_bits(&mut self.bitmap, self.pages, pages);
        self.pages = pages;
        Ok(pages)
    }

    /// Read slot `slot`'s page into `page`.
    ///
    /// # Panics
    ///
    /// `slot` is not an allocated slot.
    pub fn read_page(&mut self, slot: u64, page: &mut Page) -> Result<(), StoreError> {
        let offset = self.slot_offset(slot);
        self.store.read_at(offset, page)
    }

    /// Write `page` into slot `slot`.
    ///
    /// # Panics
    ///
    /// `slot` is not an allocated slot.
    pub fn write_page(&mut self, slot: u64, page: &Page) -> Result<(), StoreError> {
        let offset = self.slot_offset(slot);
        self.store.write_at(offset, page)
    }

    /// Slot `slot`'s byte offset in the file.
    ///
    /// # Panics
    ///
    /// `slot` is not an allocated slot.
    fn slot_offset(&self, slot: u64) -> u64 {
        assert!(
            slot >= 1 && self.is_allocated(slot),
            "paging-file slot {slot} is not an allocated slot"
        );
        slot * PAGE_BYTES as u64
    }

    /// The bitmap's live words.
    fn words(&self) -> usize {
        (self.pages as usize).div_ceil(64)
    }
}

/// The paging file as a [`PagingIo`] — the page-out/page-in store's page-level I/O over a file the
/// caller holds: slot allocation, reads and writes (each page at its slot's byte offset,
/// `slot * PAGE_BYTES`), and slot release. The boot's paging file runs this over the boot volume's
/// file layer through `PagingFileIo` (`super::store`); the host tests drive it over a RAM disk.
pub struct FileIo<'a, S: PageStore> {
    file: &'a mut PagingFile<S>,
}

impl<'a, S: PageStore> FileIo<'a, S> {
    /// The adapter over `file`.
    pub fn new(file: &'a mut PagingFile<S>) -> Self {
        FileIo { file }
    }
}

impl<S: PageStore> PagingIo for FileIo<'_, S> {
    fn allocate_slot(&mut self) -> Option<SlotId> {
        self.file.allocate_slot().map(|slot| slot as SlotId)
    }

    fn write(&mut self, slot: SlotId, page: &[u8]) -> Result<(), PageIoError> {
        let page: &Page = page.try_into().map_err(|_| PageIoError::Io)?;
        self.file
            .write_page(u64::from(slot), page)
            .map_err(|_| PageIoError::Io)
    }

    fn read(&mut self, slot: SlotId, page: &mut [u8]) -> Result<(), PageIoError> {
        let page: &mut Page = page.try_into().map_err(|_| PageIoError::Io)?;
        self.file
            .read_page(u64::from(slot), page)
            .map_err(|_| PageIoError::Io)
    }

    fn free_slot(&mut self, slot: SlotId) {
        if slot != INVALID_SLOT {
            self.file.free_slot(u64::from(slot));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::super::testkit::{page, RamDisk};
    use super::*;

    /// The file is made at the rounded-up size, empty, with slot 0 reserved and the rest free.
    #[test]
    fn create_sizes_the_file_in_whole_pages() {
        let file = PagingFile::create(RamDisk::new(u64::MAX), 10_000).unwrap();
        assert_eq!(file.pages(), 3);
        assert_eq!(file.size_bytes(), 3 * PAGE_BYTES as u64);
        assert_eq!(
            file.store().data.len(),
            3 * PAGE_BYTES,
            "the store was asked for the length"
        );
        assert_eq!(file.capacity(), 2, "slot 0 is reserved");
        assert_eq!(file.used(), 0);
        assert_eq!(file.free_slots(), 2);
        assert!(file.is_allocated(0), "slot 0 reads as taken");
        assert!(!file.is_allocated(1));
        assert!(!file.is_allocated(2));
        assert!(!file.is_allocated(3), "past the file's end reads as free");

        let file = PagingFile::create(RamDisk::new(u64::MAX), 2 * PAGE_BYTES as u64).unwrap();
        assert_eq!(file.pages(), 2, "a whole-page size is not rounded further");
        assert_eq!(file.capacity(), 1);
    }

    /// A create the store refuses comes back as its error.
    #[test]
    fn create_can_be_refused_by_the_store() {
        let disk = RamDisk::new(2 * PAGE_BYTES as u64);
        assert_eq!(
            PagingFile::create(disk, 3 * PAGE_BYTES as u64)
                .err()
                .unwrap(),
            StoreError::NoSpace
        );
        let mut disk = RamDisk::new(u64::MAX);
        disk.fail = true;
        assert_eq!(
            PagingFile::create(disk, PAGE_BYTES as u64).err().unwrap(),
            StoreError::Io
        );
    }

    /// An earlier boot's file of the right length is taken over as it is: no length is set and
    /// nothing written, its old contents left in place, and every slot but the reserved one free.
    #[test]
    fn reuse_keeps_a_file_of_the_right_length_untouched() {
        let size = 8 * PAGE_BYTES as u64;
        let mut file = PagingFile::reuse(RamDisk::holding(8, 0xC5), size, size).unwrap();
        assert_eq!(file.pages(), 8);
        assert!(file.store().lens.is_empty(), "the length was kept");
        assert!(file.store().writes.is_empty(), "nothing was written");
        assert!(
            file.store().data.iter().all(|&byte| byte == 0xC5),
            "the old contents were not cleared"
        );
        assert_eq!((file.used(), file.free_slots()), (0, 7));
        assert_eq!(file.allocate_slot(), Some(1), "slot 0 stays reserved");
        file.write_page(1, &page(0x11)).unwrap();
        let mut back = page(0);
        file.read_page(1, &mut back).unwrap();
        assert_eq!(back, page(0x11));
    }

    /// A longer file is cut back to the size and a shorter one grown, the kept part's old bytes
    /// left alone; a length off the page grid is set to whole pages.
    #[test]
    fn reuse_cuts_a_longer_file_back_and_grows_a_shorter_one() {
        let page_bytes = PAGE_BYTES as u64;
        let file =
            PagingFile::reuse(RamDisk::holding(12, 0xC5), 12 * page_bytes, 8 * page_bytes).unwrap();
        assert_eq!(file.pages(), 8);
        assert_eq!(file.store().lens, [8 * page_bytes], "cut back to the size");
        assert_eq!(file.store().data.len(), 8 * PAGE_BYTES);
        assert!(file.store().data.iter().all(|&byte| byte == 0xC5));
        assert!(!file.is_allocated(8), "past the new end is no slot");

        let file =
            PagingFile::reuse(RamDisk::holding(4, 0xC5), 4 * page_bytes, 8 * page_bytes).unwrap();
        assert_eq!(file.pages(), 8);
        assert_eq!(file.store().lens, [8 * page_bytes], "grown to the size");
        assert_eq!(file.free_slots(), 7);
        assert!(file.store().writes.is_empty(), "the growth writes nothing");

        let file = PagingFile::reuse(RamDisk::holding(4, 0), 4 * page_bytes - 100, 4 * page_bytes)
            .unwrap();
        assert_eq!(file.store().lens, [4 * page_bytes], "whole pages");

        let mut disk = RamDisk::holding(4, 0);
        disk.max = 6 * page_bytes;
        assert_eq!(
            PagingFile::reuse(disk, 4 * page_bytes, 8 * page_bytes)
                .err()
                .unwrap(),
            StoreError::NoSpace,
            "a growth the store refuses comes back as its error"
        );
    }

    /// Sizes past the bitmap's capacity are capped.
    #[test]
    fn the_size_is_capped_at_the_bitmap() {
        let file = PagingFile::create(RamDisk::new(u64::MAX), (MAX_PAGES + 8) * PAGE_BYTES as u64)
            .unwrap();
        assert_eq!(file.pages(), MAX_PAGES);
        assert_eq!(file.capacity(), MAX_PAGES - 1);
        assert_eq!(file.size_bytes(), MAX_PAGES * PAGE_BYTES as u64);
    }

    /// An empty file hands out nothing but can still grow.
    #[test]
    fn an_empty_file_hands_out_nothing() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 0).unwrap();
        assert_eq!(file.pages(), 0);
        assert_eq!(file.capacity(), 0);
        assert_eq!(file.allocate_slot(), None);
        assert_eq!(file.extend().unwrap(), EXTEND_PAGES);
        assert_eq!(file.capacity(), EXTEND_PAGES - 1);
        assert_eq!(
            file.allocate_slot(),
            Some(1),
            "slot 0 stays reserved after a growth from empty"
        );
    }

    /// Allocation takes the lowest free slot, never slot 0, and a freed slot is reused first.
    #[test]
    fn allocation_takes_the_lowest_free_slot_and_never_slot_zero() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 8 * PAGE_BYTES as u64).unwrap();
        assert_eq!(file.allocate_slot(), Some(1));
        assert_eq!(file.allocate_slot(), Some(2));
        assert_eq!(file.allocate_slot(), Some(3));
        assert_eq!(file.used(), 3);
        assert!(file.is_allocated(1) && file.is_allocated(2) && file.is_allocated(3));
        assert!(!file.is_allocated(4));
        file.free_slot(2);
        assert_eq!(
            file.allocate_slot(),
            Some(2),
            "the freed slot is the lowest free one"
        );
        assert_eq!(file.used(), 3);

        let mut tiny = PagingFile::create(RamDisk::new(u64::MAX), PAGE_BYTES as u64).unwrap();
        assert_eq!(
            tiny.capacity(),
            0,
            "a one-page file holds only the reserved slot"
        );
        assert_eq!(tiny.allocate_slot(), None);
    }

    /// Every slot comes out exactly once, in order, across a bitmap word boundary; then None.
    #[test]
    fn exhaustion_hands_out_every_slot_once_then_none() {
        let pages = 130; // past the first bitmap word
        let mut file =
            PagingFile::create(RamDisk::new(u64::MAX), pages * PAGE_BYTES as u64).unwrap();
        assert_eq!(file.capacity(), pages - 1);
        let mut slots = Vec::new();
        while let Some(slot) = file.allocate_slot() {
            assert!(slot >= 1 && slot < pages);
            slots.push(slot);
        }
        assert_eq!(slots.len(), (pages - 1) as usize);
        for (i, slot) in slots.iter().enumerate() {
            assert_eq!(*slot, i as u64 + 1, "slots come out in order");
        }
        assert_eq!(file.used(), file.capacity());
        assert_eq!(file.free_slots(), 0);
        assert_eq!(file.allocate_slot(), None);
        // frees in different words are both reused, lowest first
        file.free_slot(65);
        file.free_slot(1);
        assert_eq!(file.allocate_slot(), Some(1));
        assert_eq!(file.allocate_slot(), Some(65));
        assert_eq!(file.allocate_slot(), None);
    }

    /// A run of contiguous slots comes out whole, lowest first, across the bitmap's word
    /// boundary; a fragmented bitmap hands out none that long, and freed slots join runs again.
    #[test]
    fn a_run_of_slots_is_allocated_contiguously() {
        let pages = 70; // past the first bitmap word, so runs cross it
        let mut file =
            PagingFile::create(RamDisk::new(u64::MAX), pages * PAGE_BYTES as u64).unwrap();
        assert_eq!(
            file.allocate_slots(3),
            Some(1),
            "the first run starts at slot 1"
        );
        assert!(file.is_allocated(1) && file.is_allocated(3) && !file.is_allocated(4));
        assert_eq!(file.used(), 3);
        while file.allocate_slot() != Some(64) {}
        file.free_slot(64);
        assert_eq!(file.allocate_slot(), Some(64));
        assert_eq!(
            file.allocate_slots(4),
            Some(65),
            "slots 65-68 are the lowest free run"
        );
        assert_eq!(
            file.allocate_slots(pages),
            None,
            "no run spans the taken slots"
        );
        for slot in [1, 2, 3] {
            file.free_slot(slot);
        }
        assert_eq!(file.allocate_slots(3), Some(1));
    }

    /// A multi-page write lands at the run's first offset, whole pages through the store (the
    /// default moves them one page per call, at the slots' offsets).
    #[test]
    fn a_multi_page_write_lands_at_the_runs_first_offset() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 8 * PAGE_BYTES as u64).unwrap();
        let first = file.allocate_slots(3).unwrap();
        let mut data = vec![0u8; 3 * PAGE_BYTES];
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        file.write_pages(first, &data).unwrap();
        assert_eq!(
            file.store().writes,
            vec![
                PAGE_BYTES as u64,
                2 * PAGE_BYTES as u64,
                3 * PAGE_BYTES as u64
            ]
        );
        let mut page = [0u8; PAGE_BYTES];
        file.read_page(2, &mut page).unwrap();
        assert_eq!(&page[..], &data[PAGE_BYTES..2 * PAGE_BYTES]);
    }

    /// A multi-page read takes the run from its first offset (the default reads one page per
    /// call, at the slots' offsets) and refuses a run with a slot that is not allocated.
    #[test]
    fn a_multi_page_read_takes_the_run_from_its_first_offset() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 8 * PAGE_BYTES as u64).unwrap();
        let first = file.allocate_slots(3).unwrap();
        let mut data = vec![0u8; 3 * PAGE_BYTES];
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }
        file.write_pages(first, &data).unwrap();
        let mut back = vec![0u8; 3 * PAGE_BYTES];
        file.read_pages(first, &mut back).unwrap();
        assert_eq!(back, data);
        assert_eq!(
            file.store().reads,
            vec![
                PAGE_BYTES as u64,
                2 * PAGE_BYTES as u64,
                3 * PAGE_BYTES as u64
            ]
        );
        file.free_slot(3);
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            file.read_pages(first, &mut back)
        }));
        assert!(refused.is_err(), "slot 3 of the run is free");
    }

    /// Freeing a slot that is not allocated is refused.
    #[test]
    fn freeing_a_slot_that_is_not_allocated_panics() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 4 * PAGE_BYTES as u64).unwrap();
        assert_eq!(file.allocate_slot(), Some(1));
        for bad in [0u64, 2, 4, 100] {
            let refused =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| file.free_slot(bad)));
            assert!(refused.is_err(), "free of slot {bad} is refused");
        }
        file.free_slot(1);
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| file.free_slot(1)));
        assert!(refused.is_err(), "a double free is refused");
    }

    /// An extension grows the file on the store and frees the new slots; a refused extension
    /// leaves the file unchanged.
    #[test]
    fn extend_grows_the_file_and_frees_the_new_slots() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 4 * PAGE_BYTES as u64).unwrap();
        assert_eq!(file.allocate_slot(), Some(1));
        assert_eq!(file.allocate_slot(), Some(2));
        assert_eq!(file.allocate_slot(), Some(3));
        assert_eq!(file.allocate_slot(), None);
        let pages = file.extend().unwrap();
        assert_eq!(pages, 4 + EXTEND_PAGES);
        assert_eq!(file.pages(), pages);
        assert_eq!(file.size_bytes(), pages * PAGE_BYTES as u64);
        assert_eq!(file.store().data.len(), pages as usize * PAGE_BYTES);
        assert_eq!(file.capacity(), pages - 1);
        assert_eq!(file.used(), 3, "the taken slots stay taken");
        assert_eq!(file.free_slots(), pages - 1 - 3);
        assert_eq!(
            file.allocate_slot(),
            Some(4),
            "allocation continues past the old end"
        );

        file.store_mut().fail = true;
        assert_eq!(
            file.extend(),
            Err(StoreError::Io),
            "a failing store refuses the growth"
        );
        assert_eq!(file.pages(), pages, "the file is unchanged");
        assert_eq!(file.used(), 4);
        assert_eq!(file.allocate_slot(), Some(5), "the bitmap is unchanged");
    }

    /// An extension at the bitmap's cap has no room; one near it grows only to the cap.
    #[test]
    fn extend_at_the_bitmap_cap_has_no_room() {
        let mut file =
            PagingFile::create(RamDisk::new(u64::MAX), MAX_PAGES * PAGE_BYTES as u64).unwrap();
        assert_eq!(file.extend(), Err(StoreError::NoSpace));
        assert_eq!(file.pages(), MAX_PAGES);

        let mut file =
            PagingFile::create(RamDisk::new(u64::MAX), (MAX_PAGES - 10) * PAGE_BYTES as u64)
                .unwrap();
        assert_eq!(
            file.extend().unwrap(),
            MAX_PAGES,
            "the growth stops at the cap"
        );
    }

    /// A file given a maximum grows to it and no further; a maximum below the file's length is the
    /// length, one past the bitmap's the bitmap's.
    #[test]
    fn extend_stops_at_the_files_maximum() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 4 * PAGE_BYTES as u64).unwrap();
        file.set_maximum(4 + EXTEND_PAGES + 10);
        assert_eq!(file.extend().unwrap(), 4 + EXTEND_PAGES);
        assert_eq!(
            file.extend().unwrap(),
            4 + EXTEND_PAGES + 10,
            "the last growth is short"
        );
        assert_eq!(
            file.extend(),
            Err(StoreError::NoSpace),
            "no growth past the maximum"
        );
        assert_eq!(file.pages(), 4 + EXTEND_PAGES + 10);

        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 8 * PAGE_BYTES as u64).unwrap();
        assert_eq!(file.maximum(), MAX_PAGES, "no maximum given: the bitmap's");
        file.set_maximum(2);
        assert_eq!(file.maximum(), 8, "never below the length");
        file.set_maximum(MAX_PAGES + 1);
        assert_eq!(file.maximum(), MAX_PAGES);
    }

    /// The in-place take-over: an empty file hands out nothing and cannot grow; reset over a
    /// store, it is the file [`PagingFile::reuse`] makes; a refused length leaves it no pages.
    #[test]
    fn reset_takes_a_file_over_in_place() {
        let mut file = PagingFile::empty(RamDisk::holding(4, 0xC5));
        assert_eq!((file.pages(), file.capacity()), (0, 0));
        assert_eq!(file.allocate_slot(), None);
        assert_eq!(
            file.extend(),
            Err(StoreError::NoSpace),
            "an empty slot cannot grow"
        );

        let page_bytes = PAGE_BYTES as u64;
        file.reset(RamDisk::holding(4, 0xC5), 4 * page_bytes, 8 * page_bytes)
            .unwrap();
        assert_eq!(
            (file.pages(), file.free_slots(), file.maximum()),
            (8, 7, MAX_PAGES)
        );
        assert_eq!(file.store().lens, [8 * page_bytes], "grown to the size");
        assert_eq!(file.allocate_slot(), Some(1));

        let mut disk = RamDisk::holding(4, 0);
        disk.max = 6 * page_bytes;
        assert_eq!(
            file.reset(disk, 4 * page_bytes, 8 * page_bytes),
            Err(StoreError::NoSpace)
        );
        assert_eq!(
            (file.pages(), file.used()),
            (0, 0),
            "no pages after a refusal"
        );
        assert!(
            file.store().lens.is_empty(),
            "the caller has the store back to close"
        );
    }

    /// A page round-trips byte for byte, at its slot's offset in the store.
    #[test]
    fn a_page_round_trips_byte_for_byte() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 2 * PAGE_BYTES as u64).unwrap();
        let slot = file.allocate_slot().unwrap();
        let mut pattern = [0u8; PAGE_BYTES];
        for (i, b) in pattern.iter_mut().enumerate() {
            *b = (i as u32).wrapping_mul(7) as u8;
        }
        file.write_page(slot, &pattern).unwrap();
        assert_eq!(
            file.store().writes,
            [slot * PAGE_BYTES as u64],
            "written at the slot's offset"
        );
        let start = slot as usize * PAGE_BYTES;
        assert_eq!(&file.store().data[start..start + PAGE_BYTES], &pattern);
        let mut back = [0u8; PAGE_BYTES];
        file.read_page(slot, &mut back).unwrap();
        assert_eq!(back, pattern);
        assert_eq!(
            file.store().reads,
            [slot * PAGE_BYTES as u64],
            "read at the slot's offset"
        );
    }

    /// Writes and reads land at their own slots' offsets; a never-written slot reads as the
    /// fresh file's zeros; contents survive an extension; a re-taken slot takes a new write.
    #[test]
    fn pages_round_trip_through_the_store_at_their_offsets() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 8 * PAGE_BYTES as u64).unwrap();
        for _ in 0..7 {
            file.allocate_slot();
        }
        file.write_page(1, &page(0x11)).unwrap();
        file.write_page(5, &page(0x55)).unwrap();
        file.write_page(7, &page(0x77)).unwrap();
        assert_eq!(
            file.store().writes,
            [1, 5, 7].map(|s| s * PAGE_BYTES as u64)
        );

        let mut buf = page(0);
        file.read_page(1, &mut buf).unwrap();
        assert_eq!(buf, page(0x11));
        file.read_page(5, &mut buf).unwrap();
        assert_eq!(buf, page(0x55));
        file.read_page(7, &mut buf).unwrap();
        assert_eq!(buf, page(0x77));
        assert_eq!(file.store().reads, [1, 5, 7].map(|s| s * PAGE_BYTES as u64));

        file.read_page(3, &mut buf).unwrap();
        assert_eq!(buf, page(0), "a never-written slot reads as zeros");

        file.extend().unwrap();
        file.read_page(7, &mut buf).unwrap();
        assert_eq!(buf, page(0x77), "contents survive an extension");

        file.free_slot(5);
        assert_eq!(file.allocate_slot(), Some(5));
        file.write_page(5, &page(0xAA)).unwrap();
        file.read_page(5, &mut buf).unwrap();
        assert_eq!(buf, page(0xAA));
    }

    /// The [`FileIo`] adapter over the file: slots come out one at a time past the reserved one,
    /// each page is written and read at its slot's byte offset (`slot * PAGE_BYTES`), a freed slot
    /// is reused, the invalid slot is a no-op, and a failing store comes back as an I/O error.
    #[test]
    fn the_paging_io_adapter_moves_pages_at_their_slots_offsets() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 8 * PAGE_BYTES as u64).unwrap();

        let first = FileIo::new(&mut file).allocate_slot().unwrap();
        assert_eq!(first, 1, "slot 0 stays reserved");
        FileIo::new(&mut file).write(first, &page(0x42)).unwrap();
        assert_eq!(
            file.store().writes,
            [u64::from(first) * PAGE_BYTES as u64],
            "the page went to its slot's offset"
        );

        let mut back = page(0);
        FileIo::new(&mut file).read(first, &mut back).unwrap();
        assert_eq!(back, page(0x42), "the page came back byte for byte");
        assert_eq!(
            file.store().reads,
            [u64::from(first) * PAGE_BYTES as u64],
            "read at the slot's offset"
        );

        // A second slot lands at its own offset.
        let second = FileIo::new(&mut file).allocate_slot().unwrap();
        assert_eq!(second, 2);
        FileIo::new(&mut file).write(second, &page(0x77)).unwrap();
        assert_eq!(
            file.store().writes[1],
            u64::from(second) * PAGE_BYTES as u64
        );

        // A freed slot is handed out again, lowest first; the invalid slot frees nothing.
        FileIo::new(&mut file).free_slot(first);
        assert_eq!(FileIo::new(&mut file).allocate_slot(), Some(first));
        FileIo::new(&mut file).free_slot(INVALID_SLOT);
        assert_eq!(file.used(), 2);

        // A failing store comes back as an I/O error, from the read and the write alike.
        file.store_mut().fail = true;
        let mut back = page(0);
        assert_eq!(
            FileIo::new(&mut file).read(second, &mut back),
            Err(PageIoError::Io)
        );
        assert_eq!(
            FileIo::new(&mut file).write(second, &back),
            Err(PageIoError::Io)
        );
        assert_eq!(file.used(), 2, "both slots still held");
    }

    /// Reading or writing a slot that is not allocated is refused; a failing store comes back
    /// as its error.
    #[test]
    fn reading_or_writing_a_slot_that_is_not_allocated_panics() {
        let mut file = PagingFile::create(RamDisk::new(u64::MAX), 4 * PAGE_BYTES as u64).unwrap();
        let slot = file.allocate_slot().unwrap();
        for bad in [0u64, 2, 4, 1000] {
            let mut buf = page(0);
            let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                file.read_page(bad, &mut buf)
            }));
            assert!(refused.is_err(), "read of slot {bad} is refused");
            let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                file.write_page(bad, &buf)
            }));
            assert!(refused.is_err(), "write of slot {bad} is refused");
        }
        file.write_page(slot, &page(1)).unwrap();

        file.store_mut().fail = true;
        let mut buf = page(0);
        assert_eq!(file.read_page(slot, &mut buf), Err(StoreError::Io));
        assert_eq!(file.write_page(slot, &buf), Err(StoreError::Io));
    }
}
