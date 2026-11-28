//! The region records: Windows 2000's VADs, sorted by base in a run of pages that doubles when
//! full.

use super::{KernelPages, Region, VmError, PAGE};

/// What a view's region records of its view: the section offset and what it maps.
#[derive(Clone, Copy)]
pub(super) struct Mapped {
    pub(super) offset: u32,
    pub(super) mapping: crate::ob::Mapping,
}

/// One region's record, Windows 2000's VAD: the reservation and, for a mapped view, the view (a
/// VAD's control area), which lives and goes with its record.
#[derive(Clone, Copy)]
pub(super) struct Vad {
    pub(super) region: Region,
    pub(super) view: Option<Mapped>,
}

/// How many records a page of them holds.
const VADS_PER_PAGE: usize = PAGE as usize / core::mem::size_of::<Vad>();

/// A space's region records, sorted by base (Windows 2000's address-ordered VAD tree, so
/// MiLocateAddress is a search, not a walk): one run of nonpaged-pool pages, made at the first
/// reservation, doubled when full and kept at its peak until the space is emptied. A reservation
/// fails only when no page is left for the records (ERROR_NOT_ENOUGH_MEMORY, as Windows 2000's when
/// no pool is left for a VAD).
pub(super) struct Vads {
    /// The records, `len` of them, in a run of `pages` pages; null with no page.
    at: *mut Vad,
    len: u32,
    pages: u32,
    from: &'static KernelPages,
}

// SAFETY: the records are the space's alone (its run is no one else's), reached only through it:
// moving the space to another processor moves them with it.
unsafe impl Send for Vads {}

impl Vads {
    pub(super) const fn on(from: &'static KernelPages) -> Vads {
        Vads {
            at: core::ptr::null_mut(),
            len: 0,
            pages: 0,
            from,
        }
    }

    /// Every record, lowest base first.
    pub(super) fn all(&self) -> &[Vad] {
        if self.at.is_null() {
            return &[];
        }
        // SAFETY: the run holds `len` written records, the space's alone.
        unsafe { core::slice::from_raw_parts(self.at, self.len as usize) }
    }

    /// Every record, to change (never its base: the order holds).
    pub(super) fn all_mut(&mut self) -> &mut [Vad] {
        if self.at.is_null() {
            return &mut [];
        }
        // SAFETY: as `all`, borrowed mutably through the space.
        unsafe { core::slice::from_raw_parts_mut(self.at, self.len as usize) }
    }

    /// The record of the region holding `va`.
    pub(super) fn holding(&self, va: u32) -> Option<usize> {
        let all = self.all();
        let index = all
            .partition_point(|vad| vad.region.base <= va)
            .checked_sub(1)?;
        let region = &all[index].region;
        (va - region.base < region.size).then_some(index)
    }

    /// The record of the region based at `base`.
    pub(super) fn based(&self, base: u32) -> Option<usize> {
        self.all()
            .binary_search_by_key(&base, |vad| vad.region.base)
            .ok()
    }

    /// Insert `vad` in its place among the records (its region meets none of theirs), growing
    /// the run when it is full; no page for a larger run is VmError::NoMemory, the records as
    /// they were.
    pub(super) fn insert(&mut self, vad: Vad) -> Result<(), VmError> {
        let place = self
            .all()
            .partition_point(|other| other.region.base < vad.region.base);
        if self.len as usize == self.pages as usize * VADS_PER_PAGE {
            self.grow()?;
        }
        let at = self.at.wrapping_add(place);
        // SAFETY: the run has room for one more record past `len`; the tail moves up one place
        // (`copy` allows the overlap)...
        unsafe { core::ptr::copy(at, at.wrapping_add(1), self.len as usize - place) };
        // SAFETY: ... and the new record is written into the gap, inside the run.
        unsafe { at.write(vad) };
        self.len += 1;
        Ok(())
    }

    /// Take the record at `index` out, the ones above it moving down.
    pub(super) fn remove(&mut self, index: usize) -> Vad {
        assert!(index < self.len as usize, "a record of the space");
        let at = self.at.wrapping_add(index);
        // SAFETY: `index` names a written record (a plain `Copy` value)...
        let vad = unsafe { at.read() };
        // SAFETY: ... and the tail above it, inside the run, moves down one place.
        unsafe { core::ptr::copy(at.wrapping_add(1), at, self.len as usize - index - 1) };
        self.len -= 1;
        vad
    }

    /// A run twice the size (a page at first), the records copied over and the old run given
    /// back.
    fn grow(&mut self) -> Result<(), VmError> {
        let pages = match self.pages {
            0 => 1,
            pages => pages.checked_mul(2).ok_or(VmError::NoMemory)?,
        };
        let at = crate::slots::Pages::take(self.from, pages as usize)
            .ok_or(VmError::NoMemory)?
            .cast::<Vad>()
            .as_ptr();
        if let Some(old) = core::ptr::NonNull::new(self.at) {
            // SAFETY: the old run's `len` records into the new, larger run (two distinct runs);
            // the old run was `from`'s, taken with `self.pages` pages, and nothing refers to it
            // any more.
            unsafe { core::ptr::copy_nonoverlapping(old.as_ptr(), at, self.len as usize) };
            // SAFETY: as above: the old run, copied out, goes back to `from`.
            unsafe { crate::slots::Pages::give(self.from, old.cast(), self.pages as usize) };
        }
        self.at = at;
        self.pages = pages;
        Ok(())
    }

    /// Forget every record, the run given back.
    pub(super) fn clear(&mut self) {
        if let Some(at) = core::ptr::NonNull::new(self.at) {
            // SAFETY: the run was `from`'s, taken with `self.pages` pages; the records are copies
            // of plain values, so nothing refers to it once it goes.
            unsafe { crate::slots::Pages::give(self.from, at.cast(), self.pages as usize) };
        }
        self.at = core::ptr::null_mut();
        self.len = 0;
        self.pages = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::testkit::FakePages as Fake;
    use crate::mem::vm::{AddressSpace, Kind, GRANULARITY, PAGE_READWRITE};

    /// A budget of pages for a space's records, leaked for the test's life.
    fn budget(pages: usize) -> &'static crate::slots::HostPages {
        Box::leak(Box::new(crate::slots::HostPages::with_budget(pages)))
    }

    /// The records grow a page at a time past any fixed count, sorted by base whatever the order
    /// they came in; with no page for a larger run a reservation is ERROR_NOT_ENOUGH_MEMORY and
    /// the space stays as it was; the space's reset gives every page back.
    #[test]
    fn the_records_grow_and_give_their_pages_back() {
        let pages = budget(usize::MAX);
        let mut vm = Box::new(AddressSpace::on(pages));
        assert_eq!(pages.held(), 0, "an empty space holds no page");
        // Every other granule from the top down, then the ones between from the bottom up.
        let count = 1_100u32;
        for i in (0..count).rev() {
            vm.reserve(
                Some(0x0100_0000 + 2 * i * GRANULARITY),
                PAGE,
                PAGE_READWRITE,
                Kind::Private,
            )
            .unwrap();
        }
        for i in 0..count {
            vm.reserve(
                Some(0x0101_0000 + 2 * i * GRANULARITY),
                PAGE,
                PAGE_READWRITE,
                Kind::Private,
            )
            .unwrap();
        }
        let bases: Vec<u32> = vm.vads.all().iter().map(|vad| vad.region.base).collect();
        assert_eq!(bases.len(), 2 * count as usize);
        assert!(bases.windows(2).all(|pair| pair[0] < pair[1]), "sorted");
        let held = pages.held();
        assert!(held >= 2 * count as usize / VADS_PER_PAGE);
        for i in 0..2 * count {
            assert_eq!(
                vm.region_at(0x0100_0000 + i * GRANULARITY + 0x123)
                    .map(|r| r.base),
                Some(0x0100_0000 + i * GRANULARITY)
            );
            assert_eq!(vm.region_at(0x0100_0000 + i * GRANULARITY + PAGE), None);
        }
        // Fill the run, then find no page for the next.
        pages.set_budget(0);
        let mut more = 0;
        while vm
            .reserve(None, GRANULARITY, PAGE_READWRITE, Kind::Private)
            .is_ok()
        {
            more += 1;
        }
        assert_eq!(
            more,
            vm.vads.pages as usize * VADS_PER_PAGE - 2 * count as usize
        );
        assert_eq!(
            vm.reserve(None, GRANULARITY, PAGE_READWRITE, Kind::Private),
            Err(VmError::NoMemory)
        );
        assert_eq!(vm.vads.len as usize, 2 * count as usize + more);
        assert_eq!(pages.held(), held, "a refused growth keeps the run");
        // A release makes room again without a page.
        vm.release(&mut Fake::default(), 0x0100_0000).unwrap();
        assert!(vm
            .reserve(None, GRANULARITY, PAGE_READWRITE, Kind::Private)
            .is_ok());
        vm.reset();
        assert_eq!(pages.held(), 0, "the reset gives the pages back");
        assert_eq!(vm.region_at(0x0100_0000), None);
        pages.set_budget(1);
        vm.reserve(None, GRANULARITY, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.forget_regions();
        assert_eq!(pages.held(), 0, "so does the teardown's");
    }
}
