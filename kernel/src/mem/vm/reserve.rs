//! Reservations: where a region goes (Windows 2000's MiFindEmptyAddressRange and its top-down
//! twin) and its record made.

use super::vads::Vad;
use super::{
    page_up,
    AddressSpace,
    Kind,
    Region,
    VmError,
    GRANULARITY,
    MAXIMUM_ZERO_BITS,
    PAGE,
    USER_HIGH,
    USER_LOW,
};

/// Where a reservation without an address goes: the lowest free range below `end`, or with
/// `top_down` the highest (NtAllocateVirtualMemory's ZeroBits and MEM_TOP_DOWN).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Placement {
    pub end: u32,
    pub top_down: bool,
}

impl Placement {
    /// Anywhere in the application range, lowest first.
    pub const ANYWHERE: Placement = Placement {
        end: USER_HIGH,
        top_down: false,
    };

    /// The placement of a reservation whose base must have its `zero_bits` high bits clear (none:
    /// anywhere), top-down or not; none past [`MAXIMUM_ZERO_BITS`]. The highest address is
    /// 0xFFFFFFFF shifted right by the zero bits, as Windows 2000 takes it, within the application
    /// range.
    pub fn of(zero_bits: u32, top_down: bool) -> Option<Placement> {
        if zero_bits > MAXIMUM_ZERO_BITS {
            return None;
        }
        let end = match zero_bits {
            0 => USER_HIGH,
            bits => ((u32::MAX >> bits) as u64 + 1).min(USER_HIGH as u64) as u32,
        };
        Some(Placement { end, top_down })
    }
}

impl AddressSpace {
    /// Whether `[base, end)` meets any region: the last region based below `end` is the one
    /// reaching highest (the regions are disjoint).
    fn overlaps(&self, base: u32, end: u64) -> bool {
        let all = self.vads.all();
        let below = all.partition_point(|vad| (vad.region.base as u64) < end);
        below.checked_sub(1).is_some_and(|index| {
            all[index].region.base as u64 + all[index].region.size as u64 > base as u64
        })
    }

    /// A granularity-aligned base where `size` bytes fit between the regions, below `placement`'s
    /// end: the lowest, or the highest for a top-down placement. One sweep of the records in
    /// address order, a candidate moving past each region it meets.
    fn free_range(&self, size: u32, placement: Placement) -> Option<u32> {
        self.free_range_aligned(size, placement, GRANULARITY)
    }

    /// [`free_range`](Self::free_range) at `align` (a power of two): Windows 2000's
    /// MiFindEmptyAddressRange and MiFindEmptyAddressRangeDown, whose alignment the caller gives
    /// (the granularity for a program's reservation, a page for a TEB).
    fn free_range_aligned(&self, size: u32, placement: Placement, align: u32) -> Option<u32> {
        debug_assert!(align.is_power_of_two());
        let end = placement.end as u64;
        let size = size as u64;
        let granule = align as u64 - 1;
        let all = self.vads.all();
        let reach = |vad: &Vad| vad.region.base as u64 + vad.region.size as u64;
        if placement.top_down {
            let mut candidate = end.checked_sub(size)? & !granule;
            // The records below `next` are the ones not yet passed.
            let mut next = all.len();
            loop {
                if candidate < USER_LOW as u64 {
                    return None;
                }
                while next > 0 && all[next - 1].region.base as u64 >= candidate + size {
                    next -= 1;
                }
                // The regions the candidate meets are a run down from `next`: it moves below the
                // lowest of them.
                let mut lowest = None;
                while next > 0 && reach(&all[next - 1]) > candidate {
                    next -= 1;
                    lowest = Some(all[next].region.base as u64);
                }
                match lowest {
                    None => return Some(candidate as u32),
                    Some(below) => candidate = below.checked_sub(size)? & !granule,
                }
            }
        }
        let mut candidate = USER_LOW as u64;
        for vad in all {
            if reach(vad) <= candidate {
                continue;
            }
            if vad.region.base as u64 >= candidate + size {
                break;
            }
            candidate = reach(vad).div_ceil(align as u64) * align as u64;
        }
        (candidate + size <= end).then_some(candidate as u32)
    }

    /// Record a region exactly as given (the kernel's own areas: the image, stacks, staged pages).
    pub fn insert(&mut self, region: Region) -> Result<(), VmError> {
        if self.overlaps(region.base, region.base as u64 + region.size as u64) {
            return Err(VmError::InvalidAddress);
        }
        self.vads.insert(Vad { region, view: None })
    }

    /// Reserve `size` bytes at `address` (rounded down to the granularity, the end up to a page)
    /// or, without one, at the lowest free range. Returns the region's base.
    pub fn reserve(
        &mut self,
        address: Option<u32>,
        size: u32,
        protect: u32,
        kind: Kind,
    ) -> Result<u32, VmError> {
        self.reserve_placed(address, Placement::ANYWHERE, size, protect, kind)
    }

    /// [`reserve`](Self::reserve), a reservation without an address taking a free range as
    /// `placement` places it.
    pub fn reserve_placed(
        &mut self,
        address: Option<u32>,
        placement: Placement,
        size: u32,
        protect: u32,
        kind: Kind,
    ) -> Result<u32, VmError> {
        if size == 0 {
            return Err(VmError::InvalidParameter);
        }
        let (base, end) = match address {
            Some(address) => {
                let base = address & !(GRANULARITY - 1);
                (base, page_up(address as u64 + size as u64))
            }
            None => {
                let rounded = page_up(size as u64);
                if rounded > (USER_HIGH - USER_LOW) as u64 {
                    return Err(VmError::NoMemory);
                }
                let base = self
                    .free_range(rounded as u32, placement)
                    .ok_or(VmError::NoMemory)?;
                (base, base as u64 + rounded)
            }
        };
        if base < USER_LOW || end > USER_HIGH as u64 {
            return Err(VmError::InvalidParameter);
        }
        if self.overlaps(base, end) {
            return Err(VmError::InvalidAddress);
        }
        self.insert(Region {
            base,
            size: (end - base as u64) as u32,
            alloc_protect: protect,
            kind,
        })?;
        Ok(base)
    }

    /// Reserve `size` bytes (rounded up to pages) at the highest page-aligned range free below
    /// `end`, as Windows 2000's MiCreatePebOrTeb places a TEB: MiFindEmptyAddressRangeDown at page
    /// alignment below MM_HIGHEST_VAD_ADDRESS, each TEB a VAD of its own. Returns the base;
    /// VmError::NoMemory when no range is free, or no page is left for the record.
    pub fn reserve_pages_down(
        &mut self,
        end: u32,
        size: u32,
        protect: u32,
        kind: Kind,
    ) -> Result<u32, VmError> {
        let size = page_up(size.max(1) as u64);
        let placement = Placement {
            end: end.min(USER_HIGH),
            top_down: true,
        };
        let base = self
            .free_range_aligned(size as u32, placement, PAGE)
            .ok_or(VmError::NoMemory)?;
        self.insert(Region {
            base,
            size: size as u32,
            alloc_protect: protect,
            kind,
        })?;
        Ok(base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::testkit::{space, FakePages as Fake};
    use crate::mem::vm::{MEM_FREE, MEM_RESERVE, PAGE_NOACCESS, PAGE_READWRITE};

    /// The sweep for a free range picks what a search against every region would, bottom-up and
    /// top-down, at the granularity or a page, among regions of any alignment (the kernel's own
    /// areas are pages).
    #[test]
    fn the_free_range_sweep_finds_what_a_full_search_finds() {
        /// The search over every region the space made before its records were sorted.
        fn reference(
            regions: &[Region],
            size: u32,
            placement: Placement,
            align: u32,
        ) -> Option<u32> {
            let end = placement.end as u64;
            let meets = |candidate: u64| {
                regions.iter().filter(move |r| {
                    candidate < r.base as u64 + r.size as u64
                        && (r.base as u64) < candidate + size as u64
                })
            };
            if placement.top_down {
                let mut candidate = end.checked_sub(size as u64)? & !(align as u64 - 1);
                loop {
                    if candidate < USER_LOW as u64 {
                        return None;
                    }
                    match meets(candidate).map(|r| r.base as u64).min() {
                        None => return Some(candidate as u32),
                        Some(below) => {
                            candidate = below.checked_sub(size as u64)? & !(align as u64 - 1);
                        }
                    }
                }
            }
            let mut candidate = USER_LOW as u64;
            loop {
                if candidate + size as u64 > end {
                    return None;
                }
                match meets(candidate)
                    .map(|r| r.base as u64 + r.size as u64)
                    .max()
                {
                    None => return Some(candidate as u32),
                    Some(past) => {
                        candidate = past.div_ceil(align as u64) * align as u64;
                    }
                }
            }
        }
        let mut seed = 0x2545_F491u32;
        let mut next = move |bound: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % bound
        };
        let rounds = if cfg!(miri) { 4 } else { 60 };
        for _ in 0..rounds {
            let mut vm = Box::new(AddressSpace::new());
            // Regions of pages packed into a small window near either end, so the sizes asked
            // for meet several of them.
            for _ in 0..next(40) {
                let low = next(2) == 0;
                let page = next(0x200);
                let base = if low {
                    USER_LOW + page * PAGE
                } else {
                    USER_HIGH - 0x20_0000 + page * PAGE
                };
                let _ = vm.insert(Region {
                    base,
                    size: (1 + next(24)) * PAGE,
                    alloc_protect: PAGE_READWRITE,
                    kind: Kind::Private,
                });
            }
            let regions: Vec<Region> = vm.vads.all().iter().map(|vad| vad.region).collect();
            for _ in 0..40 {
                let size = (1 + next(48)) * PAGE;
                let placement = Placement::of(next(4) * 6, next(2) == 0).unwrap();
                // A program's reservations at the granularity, a TEB's at a page.
                let align = [GRANULARITY, PAGE][next(2) as usize];
                assert_eq!(
                    vm.free_range_aligned(size, placement, align),
                    reference(&regions, size, placement, align),
                    "{size:#x} {placement:?} {align:#x} {regions:x?}"
                );
            }
        }
    }

    /// A page-aligned top-down reservation (a TEB's): the highest free page below the end, each
    /// its own region, skipping the pages in use; a released page is the next one taken again.
    #[test]
    fn pages_down_take_the_highest_free_page() {
        let mut vm = space();
        let mut pages = Fake::default();
        let end = 0x7FFE_0000;
        vm.insert(Region {
            base: end - PAGE,
            size: PAGE,
            alloc_protect: PAGE_READWRITE,
            kind: Kind::System,
        })
        .unwrap();
        let take = |vm: &mut AddressSpace| {
            vm.reserve_pages_down(end, PAGE, PAGE_READWRITE, Kind::System)
                .unwrap()
        };
        assert_eq!(take(&mut vm), end - 2 * PAGE);
        assert_eq!(take(&mut vm), end - 3 * PAGE);
        // A program's region below them is skipped by the next.
        vm.insert(Region {
            base: end - 6 * PAGE,
            size: 2 * PAGE,
            alloc_protect: PAGE_READWRITE,
            kind: Kind::Private,
        })
        .unwrap();
        assert_eq!(take(&mut vm), end - 4 * PAGE);
        assert_eq!(take(&mut vm), end - 7 * PAGE);
        let region = vm.region_at(end - 7 * PAGE).unwrap();
        assert_eq!((region.size, region.kind), (PAGE, Kind::System));
        vm.release(&mut pages, end - 3 * PAGE).unwrap();
        assert_eq!(take(&mut vm), end - 3 * PAGE, "the highest free page again");
        assert_eq!(take(&mut vm), end - 8 * PAGE);
    }

    /// Unaddressed reservations take the lowest free granule past the regions; free memory reports
    /// up to the next region.
    #[test]
    fn reservations_fill_the_gaps() {
        let mut vm = space();
        let pages = Fake::default();
        vm.insert(Region {
            base: 0x2_0000,
            size: 0x1000,
            alloc_protect: PAGE_READWRITE,
            kind: Kind::Private,
        })
        .unwrap();
        assert_eq!(
            vm.reserve(None, 0x1000, PAGE_READWRITE, Kind::Private),
            Ok(0x1_0000)
        );
        assert_eq!(
            vm.reserve(None, 0x2_0000, PAGE_READWRITE, Kind::Private),
            Ok(0x3_0000)
        );
        let free = vm.query(&pages, 0x2_1000);
        assert_eq!(
            (free.state, free.protect, free.size, free.allocation_base),
            (MEM_FREE, PAGE_NOACCESS, 0xF000, 0)
        );
    }

    /// Placements: a reservation without an address takes the lowest free range below the zero
    /// bits' limit, or the highest with top-down; the zero bits go up to 21.
    #[test]
    fn placements_bound_and_order_the_free_ranges() {
        let mut vm = space();
        let pages = Fake::default();
        assert_eq!(Placement::of(0, false), Some(Placement::ANYWHERE));
        assert_eq!(Placement::of(1, false), Some(Placement::ANYWHERE));
        assert_eq!(
            Placement::of(2, true),
            Some(Placement {
                end: 0x4000_0000,
                top_down: true
            })
        );
        assert_eq!(Placement::of(21, false).map(|p| p.end), Some(0x800));
        assert_eq!(Placement::of(22, false), None);

        let top = Placement {
            top_down: true,
            ..Placement::ANYWHERE
        };
        let high = vm
            .reserve_placed(None, top, 0x3000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        assert_eq!(high, USER_HIGH - GRANULARITY);
        let next = vm
            .reserve_placed(None, top, 0x1_8000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        assert_eq!(next, high - 0x2_0000, "the highest granule it fits below");
        let below = Placement::of(2, true).unwrap();
        assert_eq!(
            vm.reserve_placed(None, below, PAGE, PAGE_READWRITE, Kind::Private),
            Ok(0x3FFF_0000)
        );
        assert_eq!(
            vm.reserve_placed(
                None,
                Placement::of(3, false).unwrap(),
                PAGE,
                PAGE_READWRITE,
                Kind::Private
            ),
            Ok(USER_LOW)
        );
        assert_eq!(
            vm.reserve_placed(
                Some(0x7000_0000),
                below,
                PAGE,
                PAGE_READWRITE,
                Kind::Private
            ),
            Ok(0x7000_0000),
            "an address given is taken as given"
        );
        assert_eq!(
            vm.reserve_placed(
                None,
                Placement::of(21, false).unwrap(),
                PAGE,
                PAGE_READWRITE,
                Kind::Private
            ),
            Err(VmError::NoMemory),
            "no room below 2 KiB"
        );
        assert_eq!(
            vm.reserve_placed(
                None,
                Placement::of(21, true).unwrap(),
                PAGE,
                PAGE_READWRITE,
                Kind::Private
            ),
            Err(VmError::NoMemory)
        );
        assert_eq!(vm.query(&pages, high).state, MEM_RESERVE);
    }
}
