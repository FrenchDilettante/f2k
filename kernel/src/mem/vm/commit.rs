//! Commit, decommit and release: the pages of a region charged and mapped (eagerly or on demand),
//! and given back.

use super::entries::demand_entry;
use super::protect::settle;
use super::vads::Vad;
use super::{committed_entry, decode, encode};
use super::{page_down, page_up, AddressSpace, Pages, Region, VmError, PAGE};
use crate::mem::phys::PhysAddr;
use crate::mem::pte::{self, backing_payload, backing_tag, encode_backing, frame_of};

impl AddressSpace {
    /// The pages `[address, address + size)` covers, rounded out to pages, when they lie in one
    /// region.
    pub(super) fn span(&self, address: u32, size: u32) -> Result<(Region, u32, u32), VmError> {
        let start = page_down(address);
        let end = page_up(address as u64 + size.max(1) as u64);
        let region = self.region_at(start).ok_or(VmError::InvalidAddress)?;
        if end > region.base as u64 + region.size as u64 {
            return Err(VmError::InvalidAddress);
        }
        Ok((region, start, end as u32))
    }

    /// Commit the pages `[address, address + size)` covers, in one region, with `protect`: fresh
    /// pages zeroed, committed ones keeping their contents. Returns the first page. All or nothing,
    /// as Windows 2000 charges the whole range first: every fresh frame is taken before any page is
    /// mapped, so running out (ERROR_NOT_ENOUGH_MEMORY) gives them back and leaves every page as it
    /// was.
    pub fn commit(
        &mut self,
        pages: &mut impl Pages,
        address: u32,
        size: u32,
        protect: u32,
    ) -> Result<u32, VmError> {
        let (region, start, end) = self.span(address, size)?;
        // The frames, chained through their first words until they are mapped.
        let mut chain = PhysAddr::ZERO;
        let mut taken = 0;
        let mut va = start;
        while va < end {
            if decode(pages.entry(va)).is_none() {
                let Some(frame) = pages.zeroed_frame() else {
                    release_chain(pages, chain, taken);
                    return Err(VmError::NoMemory);
                };
                pages.set_frame_word(frame, 0, chain.get());
                (chain, taken) = (frame, taken + 1);
            }
            va += PAGE;
        }
        let mut va = start;
        while va < end {
            let (frame, protect) = match decode(pages.entry(va)) {
                Some((frame, _)) => (frame, settle(region.kind, pages, frame, protect)),
                None => {
                    let frame = chain;
                    chain = PhysAddr::new(pages.frame_word(frame, 0));
                    pages.set_frame_word(frame, 0, 0);
                    (frame, protect)
                }
            };
            pages.set_entry(va, encode(frame, protect));
            va += PAGE;
        }
        Ok(start)
    }

    /// How many pages of `[address, address + size)` are not committed yet (the charge a commit
    /// of the range takes). They must lie in one region.
    pub fn uncommitted_pages(
        &self,
        pages: &impl Pages,
        address: u32,
        size: u32,
    ) -> Result<u32, VmError> {
        let (_, start, end) = self.span(address, size)?;
        let mut fresh = 0;
        let mut va = start;
        while va < end {
            if !committed_entry(pages.entry(va)) {
                fresh += 1;
            }
            va += PAGE;
        }
        Ok(fresh)
    }

    /// Commit the pages `[address, address + size)` covers, in one region, with `protect` as
    /// demand: each fresh page's entry demand-zero (guard, when guarded), no frame taken. A page
    /// already committed keeps its contents and frame and takes the new protection. Returns the
    /// first page and how many were freshly committed (the commit's charge).
    pub fn commit_demand(
        &mut self,
        pages: &mut impl Pages,
        address: u32,
        size: u32,
        protect: u32,
    ) -> Result<(u32, u32), VmError> {
        let (region, start, end) = self.span(address, size)?;
        let mut fresh = 0;
        let mut va = start;
        while va < end {
            let entry = pages.entry(va);
            if !committed_entry(entry) {
                fresh += 1;
                pages.set_entry(va, demand_entry(protect));
            } else if backing_tag(entry) != 0 {
                // A paged-out or view page keeps its backing; it takes the new protection.
                pages.set_entry(
                    va,
                    encode_backing(backing_tag(entry), backing_payload(entry), protect),
                );
            } else {
                match pte::decode(entry) {
                    // Already committed but still without a frame: re-protect the entry itself.
                    Some((_, PhysAddr::ZERO, _)) => {
                        pages.set_entry(va, demand_entry(protect));
                    }
                    Some((_, frame, _)) => {
                        let protect = settle(region.kind, pages, frame, protect);
                        pages.set_entry(va, encode(frame, protect) | entry & pte::DIRTY);
                    }
                    None => unreachable!("committed above"),
                }
            }
            va += PAGE;
        }
        Ok((start, fresh))
    }

    /// Decommit the pages `[address, address + size)` covers (size zero: the whole region, from its
    /// base). They must lie in one region. Returns how many of them were committed (the charge
    /// the decommit discharges).
    pub fn decommit(
        &mut self,
        pages: &mut impl Pages,
        address: u32,
        size: u32,
    ) -> Result<u32, VmError> {
        let (start, end) = if size == 0 {
            let region = self.region_at(address).ok_or(VmError::InvalidAddress)?;
            if region.base != address {
                return Err(VmError::InvalidAddress);
            }
            (region.base, region.base + region.size)
        } else {
            let (_, start, end) = self.span(address, size)?;
            (start, end)
        };
        Ok(self.drop_pages(pages, start, end))
    }

    /// Clear the entries of `[start, end)`, each committed page dropping its hold on the frame it
    /// names (inaccessible and guarded pages too; a demand page names none; a frame others map
    /// stays with them). A soft entry goes with its backing: a transition entry's frame freed (off
    /// its list), a paging-file entry's slot released, a prototype entry's nothing. Returns how
    /// many pages were committed (the charge discharged; a view's prototype pages were never
    /// charged).
    fn drop_pages(&self, pages: &mut impl Pages, start: u32, end: u32) -> u32 {
        let mut charged = 0;
        let mut va = start;
        while va < end {
            let entry = pages.entry(va);
            if committed_entry(entry) {
                pages.set_entry(va, 0);
                match backing_tag(entry) {
                    pte::PAGE_FILE => {
                        pages.discard_backing(pte::payload_slot(entry));
                        charged += 1;
                    }
                    pte::TRANSITION => {
                        pages.free_frame(frame_of(entry));
                        charged += 1;
                    }
                    pte::PROTOTYPE => {}
                    _ => {
                        if let Some((_, frame, _)) = pte::decode(entry) {
                            if frame != PhysAddr::ZERO {
                                pages.free_frame(frame);
                            }
                        }
                        charged += 1;
                    }
                }
            }
            va += PAGE;
        }
        charged
    }

    /// Release the region based at `address`: its pages decommitted (a view's frames stay with
    /// their section) and the reservation gone. Returns the region and how many of its pages were
    /// committed (the charge the release discharges).
    pub fn release(
        &mut self,
        pages: &mut impl Pages,
        address: u32,
    ) -> Result<(Region, u32), VmError> {
        let index = self.vads.based(address).ok_or(VmError::InvalidAddress)?;
        let Vad { region, view } = self.vads.remove(index);
        debug_assert!(view.is_none(), "a view's region goes after its view");
        let charged = self.drop_pages(pages, region.base, region.base + region.size);
        Ok((region, charged))
    }
}

/// Give back the `count` frames chained from `chain` through their first words (a commit that ran
/// out of frames).
fn release_chain(pages: &mut impl Pages, mut chain: PhysAddr, count: u32) {
    for _ in 0..count {
        let next = PhysAddr::new(pages.frame_word(chain, 0));
        pages.free_frame(chain);
        chain = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::pte::PteKind;
    use crate::mem::testkit::{space, FakePages as Fake};
    use crate::mem::vm::{
        Kind,
        GRANULARITY,
        MEM_COMMIT,
        MEM_FREE,
        MEM_PRIVATE,
        MEM_RESERVE,
        PAGE_GUARD,
        PAGE_NOACCESS,
        PAGE_READONLY,
        PAGE_READWRITE,
    };

    /// The capture's reserve, commit, decommit and release sequence, region by region.
    #[test]
    fn the_captured_virtual_sequence() {
        let mut vm = space();
        let mut pages = Fake::default();
        let one = vm.reserve(None, 1, PAGE_NOACCESS, Kind::Private).unwrap();
        assert_eq!(one % GRANULARITY, 0);
        let info = vm.query(&pages, one);
        assert_eq!(
            (
                info.state,
                info.protect,
                info.mem_type,
                info.size,
                info.allocation_protect
            ),
            (MEM_RESERVE, 0, MEM_PRIVATE, 0x1000, PAGE_NOACCESS)
        );
        vm.release(&mut pages, one).unwrap();
        assert_eq!(vm.query(&pages, one).state, MEM_FREE);

        let mib = vm
            .reserve(None, 0x10_0000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        assert_eq!(
            vm.commit(&mut pages, mib + 0x1_0000, 0x2000, PAGE_READWRITE),
            Ok(mib + 0x1_0000)
        );
        assert_eq!(vm.query(&pages, mib).size, 0x1_0000);
        let committed = vm.query(&pages, mib + 0x1_0000);
        assert_eq!(
            (committed.state, committed.protect, committed.size),
            (MEM_COMMIT, PAGE_READWRITE, 0x2000)
        );
        assert_eq!(vm.query(&pages, mib + 0x1_2000).size, 0xEE000);
        vm.decommit(&mut pages, mib + 0x1_0000, 0x2000).unwrap();
        assert_eq!(
            vm.query(&pages, mib + 0x1_0000).size,
            0xF0000,
            "the reserved run after the decommit"
        );
        assert_eq!(pages.freed.len(), 2);

        assert_eq!(
            vm.release(&mut pages, mib + 0x1000),
            Err(VmError::InvalidAddress),
            "not the base"
        );
        vm.release(&mut pages, mib).unwrap();

        assert_eq!(
            vm.reserve(Some(0x2000_0000), 0x1000, PAGE_READWRITE, Kind::Private),
            Ok(0x2000_0000)
        );
        assert_eq!(
            vm.reserve(Some(0x2000_0000), 0x1000, PAGE_READWRITE, Kind::Private),
            Err(VmError::InvalidAddress)
        );
        // A reserve-and-commit commits the whole reservation, from the rounded-down base.
        let at = vm
            .reserve(Some(0x3000_1234), 0x1000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        assert_eq!(at, 0x3000_0000);
        let size = vm.region_at(at).unwrap().size;
        vm.commit(&mut pages, at, size, PAGE_READWRITE).unwrap();
        assert_eq!(
            vm.query(&pages, at).size,
            0x3000,
            "its region: the start rounded down, the end up"
        );
        assert_eq!(
            vm.commit(&mut pages, 0x4000_0000, 0x1000, PAGE_READWRITE),
            Err(VmError::InvalidAddress)
        );
        assert_eq!(
            vm.reserve(None, 0, PAGE_READWRITE, Kind::Private),
            Err(VmError::InvalidParameter)
        );
        assert_eq!(
            vm.reserve(Some(0x8000_0000), 0x1000, PAGE_READWRITE, Kind::Private),
            Err(VmError::InvalidParameter)
        );
    }

    /// A commit is all or nothing: one that runs out of frames midway gives back every frame it
    /// took, commits no page, and leaves the committed pages it covered as they were (their
    /// protection too); with the frames to spare it commits the range, its fresh pages zeroed.
    #[test]
    fn a_commit_that_runs_out_of_frames_commits_nothing() {
        let mut vm = space();
        let mut pages = Fake::default();
        let base = vm
            .reserve(None, 0x8000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit(&mut pages, base + 0x2000, PAGE, PAGE_READONLY)
            .unwrap();
        let kept = vm.frame_at(&pages, base + 0x2000).unwrap();
        pages.set_frame_word(kept, 0, 42);
        pages.budget = Some(3);
        assert_eq!(
            vm.commit(&mut pages, base, 0x8000, PAGE_READWRITE),
            Err(VmError::NoMemory)
        );
        assert_eq!(pages.freed.len(), 3, "the frames it took went back");
        assert_eq!(pages.budget, Some(0));
        for page in (0..8).filter(|&page| page != 2) {
            assert_eq!(vm.frame_at(&pages, base + page * PAGE), None, "page {page}");
        }
        let info = vm.query(&pages, base + 0x2000);
        assert_eq!(
            (info.state, info.protect, info.size),
            (MEM_COMMIT, PAGE_READONLY, PAGE)
        );
        assert_eq!(pages.frame_word(kept, 0), 42);
        assert_eq!(vm.query(&pages, base).size, 0x2000);

        // Seven fresh pages, seven frames: the commit is whole.
        pages.budget = Some(7);
        assert_eq!(
            vm.commit(&mut pages, base, 0x8000, PAGE_READWRITE),
            Ok(base)
        );
        let info = vm.query(&pages, base);
        assert_eq!(
            (info.state, info.protect, info.size),
            (MEM_COMMIT, PAGE_READWRITE, 0x8000)
        );
        assert_eq!(
            pages.frame_word(kept, 0),
            42,
            "a committed page keeps its contents"
        );
        for page in (0..8).filter(|&page| page != 2) {
            let frame = vm.frame_at(&pages, base + page * PAGE).unwrap();
            assert_eq!(pages.frame_word(frame, 0), 0, "page {page} is zeroed");
        }
        assert_eq!(pages.budget, Some(0));
    }

    /// A demand commit charges instead of mapping: fresh pages get demand-zero entries, no frame
    /// is taken (the commit goes with none to spare), and the fresh count is the commit's charge;
    /// recommitting over committed pages keeps them and charges nothing; a mapped page a demand
    /// commit covers keeps its frame and contents.
    #[test]
    fn a_demand_commit_charges_and_writes_demand_zero_entries() {
        let mut vm = space();
        let mut pages = Fake::default();
        let base = vm
            .reserve(None, 0x8000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        assert_eq!(vm.uncommitted_pages(&pages, base, 0x8000), Ok(8));
        assert_eq!(
            vm.uncommitted_pages(&pages, base + 0x9000, PAGE),
            Err(VmError::InvalidAddress),
            "past the region"
        );
        pages.budget = Some(0);
        let (start, fresh) = vm
            .commit_demand(&mut pages, base + 0x2000, 0x4000, PAGE_READWRITE)
            .unwrap();
        assert_eq!((start, fresh), (base + 0x2000, 4));
        assert_eq!(pages.budget, Some(0), "no frame was taken");
        for page in 2..6 {
            let entry = pages.entry(base + page * PAGE);
            assert_eq!(pte::classify(entry), PteKind::DemandZero, "page {page}");
            assert_eq!(pte::decode(entry).unwrap().2, PAGE_READWRITE);
        }
        assert_eq!(pages.entry(base), 0, "outside the range stays reserved");
        // Recommit over the committed pages: nothing fresh, the entries take the new protection.
        let (start, fresh) = vm
            .commit_demand(&mut pages, base + 0x2000, 0x4000, PAGE_READONLY)
            .unwrap();
        assert_eq!((start, fresh), (base + 0x2000, 0));
        for page in 2..6 {
            let entry = pages.entry(base + page * PAGE);
            assert_eq!(pte::classify(entry), PteKind::DemandZero);
            assert_eq!(pte::decode(entry).unwrap().2, PAGE_READONLY);
        }
        // A mapped page a demand commit covers keeps its frame and contents.
        pages.budget = None;
        vm.commit(&mut pages, base, 0x2000, PAGE_READWRITE).unwrap();
        let frame = vm.frame_at(&pages, base).unwrap();
        pages.set_frame_word(frame, 0, 42);
        let (_, fresh) = vm
            .commit_demand(&mut pages, base, 0x1000, PAGE_READONLY)
            .unwrap();
        assert_eq!(fresh, 0);
        assert_eq!(vm.frame_at(&pages, base), Some(frame));
        assert_eq!(pages.frame_word(frame, 0), 42);
        let info = vm.query(&pages, base);
        assert_eq!(
            (info.state, info.protect, info.size),
            (MEM_COMMIT, PAGE_READONLY, PAGE)
        );
        // A guarded protection commits as a guard entry.
        vm.commit_demand(&mut pages, base + 0x6000, PAGE, PAGE_READWRITE | PAGE_GUARD)
            .unwrap();
        assert_eq!(pte::classify(pages.entry(base + 0x6000)), PteKind::Guard);
    }

    /// A decommit and a release return how many pages were committed (the charge they discharge)
    /// and free only the frames the entries name: a demand-zero page's decommit frees nothing, a
    /// mapped page's does.
    #[test]
    fn a_decommit_and_release_discharge_and_free_only_named_frames() {
        let mut vm = space();
        let mut pages = Fake::default();
        let base = vm
            .reserve(None, 0x8000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit_demand(&mut pages, base, 0x4000, PAGE_READWRITE)
            .unwrap();
        vm.commit(&mut pages, base + 0x4000, 0x2000, PAGE_READWRITE)
            .unwrap();
        let mapped = vm.frame_at(&pages, base + 0x4000).unwrap();
        assert_eq!(vm.decommit(&mut pages, base, 0x4000).unwrap(), 4);
        assert_eq!(pages.entry(base), 0, "the demand-zero entries went");
        assert!(pages.freed.is_empty(), "no frame was named");
        assert_eq!(vm.decommit(&mut pages, base + 0x4000, 0x2000).unwrap(), 2);
        assert_eq!(pages.freed.len(), 2, "the mapped pages' frames went back");
        assert!(pages.freed.contains(&mapped));
        assert_eq!(
            vm.decommit(&mut pages, base, 0x8000).unwrap(),
            0,
            "nothing left committed"
        );
        vm.commit_demand(&mut pages, base, 0x8000, PAGE_READWRITE)
            .unwrap();
        let (region, charged) = vm.release(&mut pages, base).unwrap();
        assert_eq!((region.base, charged), (base, 8));
        assert_eq!(vm.query(&pages, base).state, MEM_FREE);
        assert_eq!(pages.freed.len(), 2, "the demand-zero pages freed nothing");
        // A release of a region with mapped pages frees them and counts them.
        let base = vm
            .reserve(None, 0x2000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit(&mut pages, base, 0x2000, PAGE_READWRITE).unwrap();
        let frames: Vec<PhysAddr> = (0..2)
            .map(|page| vm.frame_at(&pages, base + page * PAGE).unwrap())
            .collect();
        let (_, charged) = vm.release(&mut pages, base).unwrap();
        assert_eq!(charged, 2);
        for frame in frames {
            assert!(pages.freed.contains(&frame));
        }
    }
}
