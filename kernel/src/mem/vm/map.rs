//! The kernel's own maps into a space: prepared, shared and soft pages, and a stack's planted
//! pages, each only inside a region and over an empty page.

use super::{committed_entry, decode, encode};
use super::{page_down, AddressSpace, Pages, VmError, PAGE_GUARD, PAGE_READWRITE};
use crate::mem::phys::PhysAddr;
use crate::mem::pte::EntryWord;

impl AddressSpace {
    /// Map `frame` — a page the kernel prepared itself, its contents already written — at the page
    /// holding `va`, committed with `protect`. The page must lie in a region and hold no frame yet:
    /// every user page belongs to a region, so a query, a release and the teardown all see it.
    pub fn map_frame(
        &mut self,
        pages: &mut impl Pages,
        va: u32,
        frame: PhysAddr,
        protect: u32,
    ) -> Result<(), VmError> {
        let page = page_down(va);
        if self.region_at(page).is_none() || committed_entry(pages.entry(page)) {
            return Err(VmError::InvalidAddress);
        }
        pages.set_entry(page, encode(frame, protect));
        Ok(())
    }

    /// Map a not-yet-backed page at `va` with the soft entry `entry` — a view's page before its
    /// first touch, whose backing (the section's file, the paging file's store) the fault path
    /// reads it in from. The page must lie in a region and hold no entry yet.
    pub fn map_soft(
        &mut self,
        pages: &mut impl Pages,
        va: u32,
        entry: EntryWord,
    ) -> Result<(), VmError> {
        let page = page_down(va);
        if self.region_at(page).is_none() || committed_entry(pages.entry(page)) {
            return Err(VmError::InvalidAddress);
        }
        pages.set_entry(page, entry);
        Ok(())
    }

    /// Map `frame`, which another holder owns (a section's, the kernel's), at the page holding `va`
    /// with `protect`: one more holder of it. The page must lie in a region and hold no frame yet.
    pub fn map_shared(
        &mut self,
        pages: &mut impl Pages,
        va: u32,
        frame: PhysAddr,
        protect: u32,
    ) -> Result<(), VmError> {
        self.map_frame(pages, va, frame, protect)?;
        pages.share_frame(frame);
        Ok(())
    }

    /// The frame committed at the page holding `va` (accessible or not), if any.
    pub fn frame_at(&self, pages: &impl Pages, va: u32) -> Option<PhysAddr> {
        decode(pages.entry(page_down(va))).map(|(frame, _)| frame)
    }

    /// Plant a guard page at the page holding `va`: [`Self::plant_page`] guarded.
    pub fn plant_guard(&mut self, pages: &mut impl Pages, va: u32) -> bool {
        self.plant_page(pages, va, true)
    }

    /// Plant a stack's page at the page holding `va`: a zeroed frame committed read-write, guarded
    /// when `guarded` asks, plain otherwise (the stack's last room, committed when it overflows).
    /// False, nothing planted, outside every region, over a page holding a frame, or without a
    /// frame to spare.
    pub fn plant_page(&mut self, pages: &mut impl Pages, va: u32, guarded: bool) -> bool {
        let page = page_down(va);
        if self.region_at(page).is_none() || decode(pages.entry(page)).is_some() {
            return false;
        }
        let protect = if guarded {
            PAGE_READWRITE | PAGE_GUARD
        } else {
            PAGE_READWRITE
        };
        match pages.zeroed_frame() {
            Some(frame) => {
                pages.set_entry(page, encode(frame, protect));
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::pte::{self, backing_payload, backing_tag, encode_backing, soft_protect};
    use crate::mem::testkit::{space, FakePages as Fake};
    use crate::mem::vm::{
        committed_entry,
        Kind,
        Maximum,
        Region,
        MEM_COMMIT,
        MEM_FREE,
        MEM_MAPPED,
        PAGE,
        PAGE_NOACCESS,
        PAGE_READONLY,
        PAGE_WRITECOPY,
    };

    /// The kernel's own pages map only inside a region and only over an empty page; a guard is
    /// planted the same way, and a decommit gives back a page the program made inaccessible too
    /// (its frame is still the process's).
    #[test]
    fn kernel_pages_map_inside_regions() {
        let mut vm = space();
        let mut pages = Fake::default();
        vm.insert(Region {
            base: 0x31_0000,
            size: 0x2000,
            alloc_protect: PAGE_READWRITE,
            kind: Kind::Private,
        })
        .unwrap();
        assert_eq!(
            vm.map_frame(
                &mut pages,
                0x31_0000,
                PhysAddr::new(0x0050_0000),
                PAGE_READWRITE
            ),
            Ok(())
        );
        assert_eq!(
            vm.frame_at(&pages, 0x31_0123),
            Some(PhysAddr::new(0x0050_0000))
        );
        assert_eq!(
            vm.map_frame(
                &mut pages,
                0x31_0000,
                PhysAddr::new(0x0051_0000),
                PAGE_READWRITE
            ),
            Err(VmError::InvalidAddress),
            "already mapped"
        );
        assert_eq!(
            vm.map_frame(
                &mut pages,
                0x40_0000,
                PhysAddr::new(0x0051_0000),
                PAGE_READWRITE
            ),
            Err(VmError::InvalidAddress),
            "outside every region"
        );
        assert!(vm.plant_guard(&mut pages, 0x31_1000));
        assert_eq!(
            vm.query(&pages, 0x31_1000).protect,
            PAGE_READWRITE | PAGE_GUARD
        );
        assert!(!vm.plant_guard(&mut pages, 0x31_1000), "already planted");
        assert!(
            !vm.plant_guard(&mut pages, 0x40_0000),
            "outside every region"
        );

        // The program sets the mapped page no-access: a decommit still gives its frame back.
        vm.protect(&mut pages, 0x31_0000, 0x1000, PAGE_NOACCESS)
            .unwrap();
        vm.decommit(&mut pages, 0x31_0000, 0x1000).unwrap();
        assert!(pages.freed.contains(&PhysAddr::new(0x0050_0000)));
        assert_eq!(vm.frame_at(&pages, 0x31_0000), None);

        // A release gives back the guard's frame with the region.
        let guard = vm.frame_at(&pages, 0x31_1000).unwrap();
        vm.release(&mut pages, 0x31_0000).unwrap();
        assert!(pages.freed.contains(&guard));
        assert_eq!(vm.query(&pages, 0x31_0000).state, MEM_FREE);
    }

    /// A soft backing entry round trips: its tag, its payload and its protection, and it counts as
    /// committed — a query over a view's untouched page reports MEM_COMMIT with the recorded
    /// protection, a commit charge does not count it again, and a decommit of a paging-file page
    /// releases its slot while a transition page's frame goes back.
    #[test]
    fn soft_entries_round_trip_and_count_as_committed() {
        for (tag, payload) in [
            (pte::TRANSITION, 0x0070_0000u32),
            (pte::PAGE_FILE, 5u32 << 12),
            (pte::PROTOTYPE, 0x10u32 << 12),
        ] {
            let entry = encode_backing(tag, payload, PAGE_READONLY);
            assert_eq!(backing_tag(entry), tag);
            assert_eq!(backing_payload(entry), payload);
            assert_eq!(soft_protect(entry), PAGE_READONLY);
            assert!(committed_entry(entry));
            assert!(!pte::committed(entry), "a soft entry carries no commit bit");
            assert_eq!(
                encode_backing(tag, payload, PAGE_WRITECOPY) >> pte::INDEX_SHIFT & 7,
                3
            );
        }

        let mut vm = space();
        let mut pages = Fake::default();
        let base = vm
            .reserve(None, 0x4000, PAGE_READWRITE, Kind::Mapped(Maximum::Write))
            .unwrap();
        // A view's untouched pages: prototype entries naming their section page indices.
        vm.map_soft(
            &mut pages,
            base,
            encode_backing(pte::PROTOTYPE, 0x10 << 12, PAGE_READONLY),
        )
        .unwrap();
        vm.map_soft(
            &mut pages,
            base + PAGE,
            encode_backing(pte::PROTOTYPE, 0x11 << 12, PAGE_READONLY),
        )
        .unwrap();
        assert_eq!(
            vm.uncommitted_pages(&pages, base, 0x2000),
            Ok(0),
            "already committed"
        );
        let info = vm.query(&pages, base);
        assert_eq!(
            (info.state, info.protect, info.size, info.mem_type),
            (MEM_COMMIT, PAGE_READONLY, 0x2000, MEM_MAPPED)
        );
        // A protect over them rewrites the protection, keeping the tag and payload.
        assert_eq!(
            vm.protect(&mut pages, base, 0x2000, PAGE_READWRITE),
            Ok(PAGE_READONLY)
        );
        assert_eq!(
            pages.entry(base),
            encode_backing(pte::PROTOTYPE, 0x10 << 12, PAGE_READWRITE)
        );
        // A decommit clears them and charges nothing (a view's pages were never charged).
        assert_eq!(vm.decommit(&mut pages, base, 0x2000).unwrap(), 0);
        assert_eq!(pages.entry(base), 0);

        // A paged-out private page: its decommit releases the slot and discharges the charge.
        let base = vm
            .reserve(None, 0x2000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit_demand(&mut pages, base, 0x2000, PAGE_READWRITE)
            .unwrap();
        pages.set_entry(
            base,
            encode_backing(pte::PAGE_FILE, 7 << 12, PAGE_READWRITE),
        );
        pages.set_entry(
            base + PAGE,
            encode_backing(pte::TRANSITION, 0x0070_0000, PAGE_READWRITE),
        );
        assert_eq!(vm.uncommitted_pages(&pages, base, 0x2000), Ok(0));
        assert_eq!(vm.decommit(&mut pages, base, 0x2000).unwrap(), 2);
        assert_eq!(pages.entry(base), 0);
        assert_eq!(
            pages.discarded,
            vec![7],
            "the paging-file slot was released"
        );
        assert_eq!(
            pages.freed,
            vec![PhysAddr::new(0x0070_0000)],
            "the transition frame went back"
        );
        // A recommit over a paged-out page keeps its backing and charges nothing fresh.
        pages.set_entry(
            base,
            encode_backing(pte::PAGE_FILE, 7 << 12, PAGE_READWRITE),
        );
        let (_, fresh) = vm
            .commit_demand(&mut pages, base, PAGE, PAGE_READONLY)
            .unwrap();
        assert_eq!(fresh, 0);
        assert_eq!(
            pages.entry(base),
            encode_backing(pte::PAGE_FILE, 7 << 12, PAGE_READONLY),
            "the slot rides along, re-protected"
        );
        // map_soft refuses a page outside every region or one already holding an entry.
        assert_eq!(
            vm.map_soft(
                &mut pages,
                0x6000_0000,
                encode_backing(pte::PROTOTYPE, 0, PAGE_READONLY)
            ),
            Err(VmError::InvalidAddress)
        );
        assert_eq!(
            vm.map_soft(
                &mut pages,
                base,
                encode_backing(pte::PROTOTYPE, 0, PAGE_READONLY)
            ),
            Err(VmError::InvalidAddress)
        );
    }
}
