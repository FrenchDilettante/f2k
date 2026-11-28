//! What a query of an address reports (NtQueryVirtualMemory's MEMORY_BASIC_INFORMATION).

use super::{
    page_down,
    AddressSpace,
    Info,
    Pages,
    MEM_COMMIT,
    MEM_FREE,
    MEM_RESERVE,
    PAGE,
    PAGE_NOACCESS,
    USER_HIGH,
};
use crate::mem::pte::{self, backing_tag, soft_protect};

impl AddressSpace {
    /// What a query of `address` reports.
    pub fn query(&self, pages: &impl Pages, address: u32) -> Info {
        let start = page_down(address);
        let Some(region) = self.region_at(start) else {
            let all = self.vads.all();
            let next = all
                .get(all.partition_point(|vad| vad.region.base <= start))
                .map_or(USER_HIGH, |vad| vad.region.base);
            return Info {
                base: start,
                allocation_base: 0,
                allocation_protect: 0,
                size: next.saturating_sub(start),
                state: MEM_FREE,
                protect: PAGE_NOACCESS,
                mem_type: 0,
            };
        };
        let state_of = |va: u32| {
            let entry = pages.entry(va);
            match pte::decode(entry) {
                Some((_, _, protect)) => (MEM_COMMIT, protect),
                // A soft backing entry (a view's untouched page, a paged-out page) is committed,
                // with the protection its index bits record.
                None if backing_tag(entry) != 0 => (MEM_COMMIT, soft_protect(entry)),
                None => (MEM_RESERVE, 0),
            }
        };
        let first = state_of(start);
        let end = region.base + region.size;
        let mut va = start + PAGE;
        while va < end && state_of(va) == first {
            va += PAGE;
        }
        Info {
            base: start,
            allocation_base: region.base,
            allocation_protect: region.alloc_protect,
            size: va - start,
            state: first.0,
            protect: first.1,
            mem_type: region.kind.mem_type(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::phys::PhysAddr;
    use crate::mem::pte::PteKind;
    use crate::mem::testkit::{space, FakePages as Fake};
    use crate::mem::vm::{Kind, MEM_PRIVATE, PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE};

    /// A query over the demand entries: the committed run reports MEM_COMMIT with the recorded
    /// protection, the reserved run past it MEM_RESERVE with none, and an entry of every other
    /// committed kind (a transition one naming its frame) reports committed too.
    #[test]
    fn a_query_reports_over_the_new_entry_kinds() {
        let mut vm = space();
        let mut pages = Fake::default();
        let base = vm
            .reserve(None, 0x1_0000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit_demand(&mut pages, base, 0x4000, PAGE_READWRITE)
            .unwrap();
        let head = vm.query(&pages, base);
        assert_eq!(
            (head.state, head.protect, head.size, head.mem_type),
            (MEM_COMMIT, PAGE_READWRITE, 0x4000, MEM_PRIVATE)
        );
        let middle = vm.query(&pages, base + 0x4000);
        assert_eq!(
            (middle.state, middle.protect, middle.size),
            (MEM_RESERVE, 0, 0xC000)
        );
        // A transition-kind entry (committed, its frame named, not present) is committed.
        pages.set_entry(
            base + 0x8000,
            pte::encode(
                PteKind::Transition,
                PhysAddr::new(0x0070_0000),
                PAGE_READONLY,
            ),
        );
        let at = vm.query(&pages, base + 0x8000);
        assert_eq!(
            (at.state, at.protect, at.size),
            (MEM_COMMIT, PAGE_READONLY, PAGE)
        );
        // A guard entry reports its protection with the guard flag.
        pages.set_entry(
            base + 0x9000,
            pte::encode(
                PteKind::Guard,
                PhysAddr::new(0x0071_0000),
                PAGE_READWRITE | PAGE_GUARD,
            ),
        );
        let guard = vm.query(&pages, base + 0x9000);
        assert_eq!(
            (guard.state, guard.protect),
            (MEM_COMMIT, PAGE_READWRITE | PAGE_GUARD)
        );
    }
}
