// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The mapped views a space records, each in its region's record.

use super::vads::Mapped;
use super::{AddressSpace, View};

impl AddressSpace {
    /// Record a view mapped at `base` of `mapping` (from offset zero) in the region based there;
    /// false when no region starts there, or its record holds a view already.
    pub fn add_view(&mut self, base: u32, mapping: crate::ob::Mapping) -> bool {
        self.add_view_at(base, 0, mapping)
    }

    /// Record a view mapped at `base` from `offset` of `mapping` in the region based there (the
    /// mapper's last step): false when no region starts there or it holds a view already (neither
    /// happens to a mapper's own region: no other thread frees it, and an unmap finds no view yet).
    pub fn add_view_at(&mut self, base: u32, offset: u32, mapping: crate::ob::Mapping) -> bool {
        let Some(index) = self.vads.based(base) else {
            return false;
        };
        let vad = &mut self.vads.all_mut()[index];
        if vad.view.is_some() {
            return false;
        }
        vad.view = Some(Mapped { offset, mapping });
        true
    }

    /// What the view at `base` maps; none when no view starts there.
    pub fn view_at(&self, base: u32) -> Option<crate::ob::Mapping> {
        let index = self.vads.based(base)?;
        self.vads.all()[index].view.map(|view| view.mapping)
    }

    /// Forget the view at `base`, returning it whole; none when no view starts there. Its region
    /// stays until its release.
    pub fn take_view(&mut self, base: u32) -> Option<View> {
        let index = self.vads.based(base)?;
        let view = self.vads.all_mut()[index].view.take()?;
        Some(View {
            base,
            offset: view.offset,
            mapping: view.mapping,
        })
    }

    /// Forget the lowest view based at `from` or above, returning it whole (its region stays until
    /// its release). The teardown takes them one at a time, lowest first as Windows 2000's
    /// MmCleanProcessAddressSpace does, each reference dropped outside the space's lock.
    pub fn take_view_from(&mut self, from: u32) -> Option<View> {
        let start = self
            .vads
            .all()
            .partition_point(|vad| vad.region.base < from);
        self.vads.all_mut()[start..]
            .iter_mut()
            .find_map(|vad| Some((vad.region.base, vad.view.take()?)))
            .map(|(base, view)| View {
                base,
                offset: view.offset,
                mapping: view.mapping,
            })
    }
}

#[cfg(test)]
mod tests {
    use crate::mem::phys::PhysAddr;
    use crate::mem::testkit::{section, space, view_region, FakePages as Fake};
    use crate::mem::vm::{
        AddressSpace,
        Kind,
        Maximum,
        Pages,
        GRANULARITY,
        MEM_FREE,
        PAGE,
        PAGE_READWRITE,
    };

    /// The views a space records, each in its region's record: one per region, found by its
    /// base, none without a region, as many as there are regions (past the 128 a fixed table
    /// held), and every one handed back, lowest first, when the space goes.
    #[test]
    fn the_space_records_its_views() {
        use crate::ob::{Mapping, SegmentId};
        let mut space = Box::new(AddressSpace::new());
        assert!(
            !space.add_view_at(0x30_0000, 0, section(1)),
            "no region, no view"
        );
        view_region(&mut space, 0x30_0000);
        view_region(&mut space, 0x31_0000);
        assert!(space.add_view_at(0x30_0000, 0, section(1)));
        assert!(space.add_view_at(0x31_0000, 0x10000, section(2)));
        assert!(
            !space.add_view_at(0x30_0000, 0, section(9)),
            "one view a region"
        );
        assert_eq!(
            space.take_view(0x30_1000),
            None,
            "a view is named by its base"
        );
        let taken = space.take_view(0x30_0000).unwrap();
        assert_eq!((taken.offset, taken.mapping), (0, section(1)));
        assert_eq!(space.take_view(0x30_0000), None, "a view goes once");
        assert!(
            space.region_at(0x30_0000).is_some(),
            "its region stays until its release"
        );
        // Far past the old table's 128, reserved top-down so the records insert below the others.
        for index in (1..300u32).rev() {
            let base = 0x40_0000 + index * GRANULARITY;
            view_region(&mut space, base);
            assert!(space.add_view_at(base, 0, section(3)));
        }
        let image = Mapping::Image(SegmentId {
            index: 5,
            generation: 1,
        });
        assert_eq!(
            space.take_view(0x41_0000).map(|v| v.mapping),
            Some(section(3))
        );
        assert!(
            space.add_view_at(0x41_0000, 0, image),
            "an image's view maps its segment"
        );
        assert_eq!(space.view_at(0x41_0000), Some(image));
        let mut released = Vec::new();
        let mut from = 0;
        while let Some(view) = space.take_view_from(from) {
            from = view.base + 1;
            released.push(view);
        }
        assert_eq!(released.len(), 300);
        assert!(
            released.windows(2).all(|pair| pair[0].base < pair[1].base),
            "lowest first"
        );
        assert_eq!(released[0].mapping, section(2));
        assert_eq!(released[1].mapping, image);
        assert!(space.take_view_from(0).is_none() && space.view_at(0x31_0000).is_none());
    }

    /// A view is recorded in its region once its pages are mapped; with no region at its base, or
    /// one recording another view, the view is refused and the space left as it was; the view's
    /// region goes after its view, its pages' holds on the section's frames with it.
    #[test]
    fn a_view_recorded_in_its_region() {
        let mut vm = space();
        let mut pages = Fake::default();
        assert!(!vm.add_view_at(0x4000_0000, 0, section(1)));
        let view = vm
            .reserve(None, PAGE, PAGE_READWRITE, Kind::Mapped(Maximum::Write))
            .unwrap();
        pages.holders.insert(PhysAddr::new(0x0070_0000), 0);
        vm.map_shared(&mut pages, view, PhysAddr::new(0x0070_0000), PAGE_READWRITE)
            .unwrap();
        assert!(vm.add_view_at(view, 0x20000, section(1)));
        assert_eq!(vm.view_at(view), Some(section(1)));
        assert!(
            !vm.add_view_at(view, 0, section(2)),
            "the region records a view already"
        );
        assert_eq!(vm.view_at(view), Some(section(1)), "which stays");
        assert!(pages.frame_shared(PhysAddr::new(0x0070_0000)));
        assert_eq!(
            vm.take_view(view).map(|v| (v.offset, v.mapping)),
            Some((0x20000, section(1)))
        );
        vm.release(&mut pages, view).unwrap();
        assert_eq!(vm.query(&pages, view).state, MEM_FREE);
        assert!(
            !pages.frame_shared(PhysAddr::new(0x0070_0000)),
            "the view's hold went"
        );
        assert!(
            !pages.freed.contains(&PhysAddr::new(0x0070_0000)),
            "the section keeps it"
        );
    }
}
