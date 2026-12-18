//! The boot memory plan: which frames the boot hands to the frame database, decided from the boot
//! record's memory picture alone ([`crate::boot::handoff`]: the memory map's runs, or the size of
//! memory from 1 MiB on), and where the frame database goes.
//!
//! Pure and host-tested: the plan turns the map's runs into usable frame ranges, keeps the kernel
//! image's frames and the spans it withholds (the disk module's, the frame database's own), lets a
//! reservation win over an available run covering the same frame, and says whether the real-mode
//! trampoline's run is free.

use core::ops::Range;

use super::frame::{FRAME_ENTRY_BYTES, PHYSICAL_FRAME_LIMIT};
use super::layout::{FRAME_DATABASE, KERNEL_IMAGE};
use super::phys::{self, Pfn};
pub use crate::boot::handoff::{MemoryRun, MemorySource, MEMORY_AVAILABLE};

/// How many frame spans a plan withholds besides the kernel's: the disk image's module, the
/// driver image's module (the fastfat.sys boot module, when the loader carries it), the frame
/// database's storage and its page tables — with headroom for further boot modules a loader may
/// carry (a fifth withheld span panics the boot rather than silently releasing a module's
/// frames, so the count is deliberately above the current four).
pub const WITHHELD_SPANS: usize = 6;

/// A validated run of usable frames: `first`, `first + 1`, ..., `first + count - 1`, where every
/// frame is 4 KiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsableRange {
    pub first: Pfn,
    pub count: u32,
}

impl UsableRange {
    /// The frame numbers of this range.
    pub fn frames(&self) -> Range<Pfn> {
        self.first..self.first + self.count
    }

    /// Whether `frame` is one of this range's.
    pub fn holds(&self, frame: Pfn) -> bool {
        frame >= self.first && frame - self.first < self.count
    }
}

/// What the boot does with physical memory: which frames it releases to the frame database and
/// whether the real-mode trampoline's run can be reserved, decided from the boot record's memory
/// picture alone.
#[derive(Clone)]
pub struct BootMemoryPlan<'a> {
    /// The memory map's runs; none when the `mem_upper` fallback applies.
    map: Option<&'a [MemoryRun]>,
    /// The fallback's one region from 1 MiB on; none with a map (or a hint too small to hold a
    /// frame).
    upper: Option<UsableRange>,
    /// The frames the kernel image occupies.
    kernel: Range<Pfn>,
    /// The frame spans withheld besides the kernel's ([`Self::withholding`]): a boot module's (the
    /// disk image's) and the frame database's own; empty spans by default.
    withheld: [Range<Pfn>; WITHHELD_SPANS],
    /// The frames past the last one a frame number reaches (the physical address space's).
    max_frames: usize,
}

impl<'a> BootMemoryPlan<'a> {
    /// The plan for the memory picture `source`. The kernel image's frames `kernel` are never
    /// released, nor any frame at or past `max_frames`.
    pub fn new(source: MemorySource<'a>, kernel: Range<Pfn>, max_frames: usize) -> Self {
        let (map, upper) = match source {
            MemorySource::Map(map) => (Some(map), None),
            // No memory map: usable memory is one region starting at 1 MiB.
            MemorySource::UpperMemory { kib } => (
                None,
                usable_frames_in(0x10_0000, u64::from(kib) * 1024, max_frames),
            ),
        };
        BootMemoryPlan {
            map,
            upper,
            kernel,
            withheld: [const { Pfn::ZERO..Pfn::ZERO }; WITHHELD_SPANS],
            max_frames,
        }
    }

    /// The plan, the frames `span` withheld as the kernel image's are: never released. A boot
    /// module's, which the kernel keeps reading, and the frame database's own storage and tables.
    ///
    /// # Panics
    ///
    /// The plan withholds [`WITHHELD_SPANS`] non-empty spans already.
    pub fn withholding(mut self, span: Range<Pfn>) -> Self {
        if span.start >= span.end {
            return self;
        }
        let slot = self
            .withheld
            .iter_mut()
            .find(|slot| slot.start >= slot.end)
            .expect("the plan withholds too many spans");
        *slot = span;
        self
    }

    /// The frames past the highest usable one: the frame database describes `[0, end)`. Zero when
    /// no range holds a frame.
    pub fn frames_end(&self) -> Pfn {
        self.ranges()
            .map(|range| range.first + range.count)
            .max()
            .unwrap_or(Pfn::ZERO)
    }

    /// The usable frames the memory picture describes, reservations aside: the pages of physical
    /// memory (SystemBasicInformation's NumberOfPhysicalPages), whatever the kernel holds of them.
    pub fn physical_pages(&self) -> u32 {
        let whole = BootMemoryPlan {
            kernel: Pfn::ZERO..Pfn::ZERO,
            withheld: [const { Pfn::ZERO..Pfn::ZERO }; WITHHELD_SPANS],
            ..self.clone()
        };
        whole.released_runs().map(|run| run.end - run.start).sum()
    }

    /// The highest `count` consecutive frames the plan releases below frame `limit`: none when no
    /// released run holds that many there.
    pub fn highest_released(&self, count: u32, limit: Pfn) -> Option<Range<Pfn>> {
        self.released_runs()
            .filter_map(|run| {
                let end = run.end.min(limit);
                (end >= run.start && end - run.start >= count).then(|| end - count..end)
            })
            .max_by_key(|run| run.end)
    }

    /// Whether the plan follows the memory map (rather than the `mem_upper` fallback).
    pub fn uses_map(&self) -> bool {
        self.map.is_some()
    }

    /// The usable frame ranges, in the map's run order (the fallback's one region otherwise).
    /// Ranges may overlap each other: each frame is released once, by the first.
    pub fn ranges(&self) -> impl Iterator<Item = UsableRange> + '_ {
        usable_ranges(self.map.unwrap_or(&[]), self.max_frames).chain(self.upper)
    }

    /// Whether a frame of a usable range is released: not the kernel image's nor the withheld
    /// module's, and not covered by a reservation record.
    pub fn releases(&self, frame: Pfn) -> bool {
        !self.kernel.contains(&frame)
            && !self.withheld.iter().any(|span| span.contains(&frame))
            && !self.map.is_some_and(|map| frame_is_reserved(map, frame))
    }

    /// The frames the plan releases, in the order releasing each usable range's frames in turn
    /// would ([`Self::ranges`], skipping those [`Self::releases`] keeps and those an earlier range
    /// already holds), as runs of consecutive frames: the boot links each run at once.
    pub fn released_runs(&self) -> impl Iterator<Item = Range<Pfn>> + '_ {
        self.ranges().enumerate().flat_map(move |(index, range)| {
            let end = u64::from(range.first) + u64::from(range.count);
            let mut at = u64::from(range.first);
            core::iter::from_fn(move || loop {
                if at >= end {
                    return None;
                }
                let kept = self.kept_spans(index).filter(|span| span.contains(&at));
                if let Some(past) = kept.map(|span| span.end).max() {
                    at = past;
                    continue;
                }
                let stop = self
                    .kept_spans(index)
                    .map(|span| span.start)
                    .filter(|&start| start > at)
                    .fold(end, u64::min);
                let run = Pfn::new(at as u32)..Pfn::new(stop as u32);
                at = stop;
                return Some(run);
            })
        })
    }

    /// The frame spans not released from the usable range at `index` of [`Self::ranges`]: the
    /// kernel image's, the withheld module's, every frame a reservation record covers any byte of,
    /// and the earlier ranges'. Frame numbers are widened so a record's end cannot overflow.
    fn kept_spans(&self, index: usize) -> impl Iterator<Item = Range<u64>> + '_ {
        let widen = |span: &Range<Pfn>| u64::from(span.start)..u64::from(span.end);
        let reserved = self
            .map
            .unwrap_or(&[])
            .iter()
            .filter(|run| run.kind != MEMORY_AVAILABLE && run.len != 0)
            .map(|run| run.base / 4096..run.end().div_ceil(4096));
        let earlier = self
            .ranges()
            .take(index)
            .map(move |range| widen(&range.frames()));
        core::iter::once(&self.kernel)
            .chain(&self.withheld)
            .map(widen)
            .chain(reserved)
            .chain(earlier)
    }

    /// Whether every frame of `run` is released, so the run can be taken out of the free lists
    /// whole. Under the fallback no run is: it vouches for no frame below 1 MiB.
    pub fn reserves(&self, run: Range<Pfn>) -> bool {
        self.uses_map()
            && phys::frames(run)
                .all(|frame| self.releases(frame) && self.ranges().any(|r| r.holds(frame)))
    }
}

/// The frames the kernel image window maps: physical `[0, 16 MiB)`, written through the window
/// before any other mapping exists.
const IMAGE_WINDOW_FRAMES: Pfn = Pfn::new(KERNEL_IMAGE.size() / PAGE_SIZE);

/// The bytes of a page, as the database's sizing counts them.
const PAGE_SIZE: u32 = 4096;

/// The entries of a page table.
const PT_ENTRIES: usize = 1024;

/// Where the frame database goes, decided from the boot's memory plan alone, before the database
/// exists: how many frames it describes, the frames holding its entries, and the frames of the page
/// tables that map them at [`FRAME_DATABASE`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DatabasePlacement {
    /// The frames the database describes, `[0, frames)`: up to the highest usable frame.
    pub frames: Pfn,
    /// The frames holding the entries, consecutive: the highest run the plan releases that holds
    /// them, so the kernel image window's frames stay for the boot's tables.
    pub storage: Range<Pfn>,
    /// The page tables' frames, consecutive, inside the kernel image window (the boot writes them
    /// through it before the region is mapped): the highest such run the plan releases.
    pub tables: Range<Pfn>,
}

impl DatabasePlacement {
    /// The placement for `plan`: none when the plan has no usable frame, or no released run holds
    /// the entries or (inside the window) the tables.
    pub fn new(plan: &BootMemoryPlan) -> Option<DatabasePlacement> {
        let frames = plan.frames_end();
        if frames == Pfn::ZERO {
            return None;
        }
        let pages = Self::pages(frames);
        let tables =
            plan.highest_released(pages.div_ceil(PT_ENTRIES as u32), IMAGE_WINDOW_FRAMES)?;
        let storage = plan
            .clone()
            .withholding(tables.clone())
            .highest_released(pages, Pfn::new(u32::MAX))?;
        Some(DatabasePlacement {
            frames,
            storage,
            tables,
        })
    }

    /// The pages `frames` entries take.
    pub fn pages(frames: Pfn) -> u32 {
        (frames.index() * FRAME_ENTRY_BYTES).div_ceil(PAGE_SIZE as usize) as u32
    }
}

// The largest database fits its region, its tables one per directory entry.
const _: () = assert!(
    PHYSICAL_FRAME_LIMIT * FRAME_ENTRY_BYTES <= FRAME_DATABASE.size() as usize
        && (PHYSICAL_FRAME_LIMIT * FRAME_ENTRY_BYTES).div_ceil(PAGE_SIZE as usize)
            <= FRAME_DATABASE.entries * PT_ENTRIES
);

/// Convert one available region (byte granularity) into usable frames.
///
/// The base is rounded up to 4 KiB; the end is rounded down and clamped to the frame table's
/// capacity. Frame 0 (the real-mode interrupt vector area) is never handed out. Returns `None` for
/// regions that hold no whole usable frame.
pub fn usable_frames_in(base: u64, len: u64, max_frames: usize) -> Option<UsableRange> {
    if len == 0 {
        return None;
    }
    let end = base.checked_add(len)?;
    let end = end.min(max_frames as u64 * 4096);
    let base_up = base.checked_add(4095)? & !4095u64;
    if end <= base_up {
        return None;
    }
    let mut first = Pfn::new((base_up / 4096) as u32);
    let mut count = ((end - base_up) / 4096) as u32;
    if first == Pfn::ZERO {
        // Frame 0 holds the IVT and BIOS data area; keep it.
        first = Pfn::new(1);
        count = count.saturating_sub(1);
    }
    if count == 0 {
        return None;
    }
    Some(UsableRange { first, count })
}

/// The usable frame ranges of every available run of `map`, in run order. Ranges may overlap each
/// other or a reservation: firmware maps do both. [`frame_is_reserved`] answers the second; the
/// caller's frame database answers the first.
pub fn usable_ranges(
    map: &[MemoryRun],
    max_frames: usize,
) -> impl Iterator<Item = UsableRange> + '_ {
    map.iter()
        .filter(|run| run.kind == MEMORY_AVAILABLE)
        .filter_map(move |run| usable_frames_in(run.base, run.len, max_frames))
}

/// Whether any run of `map` that is not available RAM covers any byte of `frame`. A frame an
/// available run also lists is still not free to use: the reservation wins.
pub fn frame_is_reserved(map: &[MemoryRun], frame: Pfn) -> bool {
    let start = u64::from(frame) * 4096;
    let end = start + 4096;
    map.iter().any(|run| {
        run.kind != MEMORY_AVAILABLE && run.len != 0 && run.base < end && run.end() > start
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::frame::PHYSICAL_FRAME_LIMIT as MAX_FRAMES;

    /// The kernel image's frames, as the boot's plan sees them.
    const KERNEL: Range<Pfn> = Pfn::new(0x100)..Pfn::new(0x200);

    /// One run of the map.
    fn run(base: u64, len: u64, kind: u32) -> MemoryRun {
        MemoryRun { base, len, kind }
    }

    /// The plan over `map`.
    fn plan(map: &[MemoryRun]) -> BootMemoryPlan<'_> {
        BootMemoryPlan::new(MemorySource::Map(map), KERNEL, MAX_FRAMES)
    }

    /// The fallback's plan: `kib` KiB from 1 MiB on.
    fn upper(kib: u32) -> BootMemoryPlan<'static> {
        BootMemoryPlan::new(MemorySource::UpperMemory { kib }, KERNEL, MAX_FRAMES)
    }

    /// The map's available runs become the plan's ranges; the fallback's is one region from 1 MiB.
    #[test]
    fn the_map_or_the_fallback_gives_the_ranges() {
        let map = [
            run(0, 0x9_FC00, MEMORY_AVAILABLE),
            run(0x10_0000, 0x10_0000, MEMORY_AVAILABLE),
        ];
        let plan = plan(&map);
        assert!(plan.uses_map());
        assert_eq!(
            plan.ranges().collect::<Vec<_>>(),
            [
                UsableRange {
                    first: Pfn::new(1),
                    count: 158
                },
                UsableRange {
                    first: Pfn::new(0x100),
                    count: 0x100
                }
            ]
        );
        let fallback = upper(1024);
        assert!(!fallback.uses_map());
        assert_eq!(
            fallback.ranges().collect::<Vec<_>>(),
            [UsableRange {
                first: Pfn::new(0x100),
                count: 256
            }]
        );
    }

    /// Runs at the top of the 64-bit space: no overflow, no wrap to frame 0, and a reservation
    /// there covers nothing low.
    #[test]
    fn runs_at_the_top_of_the_address_space_wrap_to_nothing() {
        let map = [
            run(0xFFFF_FFFF_FFFF_F000, 0x1000, MEMORY_AVAILABLE),
            run(0xFFFF_FFFF_FFFF_0000, 0x2_0000, MEMORY_AVAILABLE),
            run(0x1000, u64::MAX, MEMORY_AVAILABLE),
            run(u64::MAX - 10, 100, 2),
        ];
        assert_eq!(usable_ranges(&map, MAX_FRAMES).count(), 0);
        for frame in 0..0x20 {
            assert!(
                !frame_is_reserved(&map, Pfn::new(frame)),
                "frame {frame:#x}"
            );
        }
    }

    /// The plan withholds the kernel image's frames and the reserved ones.
    #[test]
    fn the_plan_withholds_the_kernel_and_reservations() {
        let map = [
            run(0, 0x80_0000, MEMORY_AVAILABLE),
            run(0x30_0000, 0x1000, 2),
        ];
        let plan = plan(&map);
        assert!(plan.releases(Pfn::new(0xFF)));
        assert!(!plan.releases(Pfn::new(0x100)) && !plan.releases(Pfn::new(0x1FF)));
        assert!(plan.releases(Pfn::new(0x200)));
        assert!(!plan.releases(Pfn::new(0x300)));
        assert!(plan.releases(Pfn::new(0x301)));
    }

    /// The frames the boot released one at a time: each usable range's in turn, those the plan
    /// releases and no earlier range released.
    fn released_one_at_a_time(plan: &BootMemoryPlan) -> Vec<Pfn> {
        let mut listed = vec![false; MAX_FRAMES];
        let mut released = Vec::new();
        for range in plan.ranges() {
            for frame in phys::frames(range.frames()) {
                if !listed[frame.index()] && plan.releases(frame) {
                    listed[frame.index()] = true;
                    released.push(frame);
                }
            }
        }
        released
    }

    /// The released runs hold the frames releasing one at a time would, in the same order, each run
    /// non-empty: over overlapping available runs, reservations inside them on and off frame
    /// boundaries (one reaching the address space's end), the kernel image, a module, the frame
    /// table's capacity, and the fallback's one region.
    #[test]
    fn the_released_runs_are_the_frames_released_one_at_a_time() {
        let map = [
            run(0, 0x9_FC00, MEMORY_AVAILABLE),
            run(0x9_F000, 0x6_1000, 2),
            run(0x10_0000, 0x7F0_0000, MEMORY_AVAILABLE),
            run(0x30_0800, 0x1000, 2),
            run(0x40_0000, 0x10, 3),
            run(0x5F_0000, 0x40_0000, MEMORY_AVAILABLE),
            run(0x7FF_0000, 0, 2),
            run(0xFFFF_0000, u64::MAX, 2),
            run(0x800_0000, 0x1000_0000, MEMORY_AVAILABLE),
            run(0x1_0000_0000, 0x1000_0000, MEMORY_AVAILABLE),
        ];
        let plans = [
            plan(&map),
            plan(&map).withholding(Pfn::new(0x700)..Pfn::new(0x900)),
            plan(&map).withholding(Pfn::new(0x1F0)..Pfn::new(0x210)),
            upper(64 * 1024).withholding(Pfn::new(0x2000)..Pfn::new(0x2001)),
        ];
        for plan in &plans {
            let runs: Vec<Range<Pfn>> = plan.released_runs().collect();
            assert!(runs.iter().all(|run| !run.is_empty()));
            let frames: Vec<Pfn> = runs.into_iter().flat_map(phys::frames).collect();
            assert_eq!(frames, released_one_at_a_time(plan));
        }
    }

    /// QEMU's map for `-m 4G` on the i440FX machine: conventional memory, the BIOS area, RAM from
    /// 1 MiB up to the PCI hole at 3 GiB (its last 128 KiB the firmware's), the hole's
    /// reservations, and the gigabyte past 4 GiB.
    const FOUR_GIB: [MemoryRun; 8] = [
        MemoryRun {
            base: 0,
            len: 0x9_FC00,
            kind: MEMORY_AVAILABLE,
        },
        MemoryRun {
            base: 0x9_FC00,
            len: 0x400,
            kind: 2,
        },
        MemoryRun {
            base: 0xF_0000,
            len: 0x1_0000,
            kind: 2,
        },
        MemoryRun {
            base: 0x10_0000,
            len: 0xBFEE_0000,
            kind: MEMORY_AVAILABLE,
        },
        MemoryRun {
            base: 0xBFFE_0000,
            len: 0x2_0000,
            kind: 2,
        },
        MemoryRun {
            base: 0xFEFF_C000,
            len: 0x4000,
            kind: 2,
        },
        MemoryRun {
            base: 0xFFFC_0000,
            len: 0x4_0000,
            kind: 2,
        },
        MemoryRun {
            base: 0x1_0000_0000,
            len: 0x4000_0000,
            kind: MEMORY_AVAILABLE,
        },
    ];

    /// The plan describes frames up to the highest usable one below 4 GiB, and counts the usable
    /// ones, reservations aside, whatever the kernel withholds: memory past 4 GiB is out of a
    /// 32-bit physical address's reach.
    #[test]
    fn the_plan_sizes_memory_up_to_4_gib() {
        let plan = plan(&FOUR_GIB);
        assert_eq!(plan.frames_end(), Pfn::new(0xBFFE0));
        // Frames 1..0x9F, then 0x100..0xBFFE0: the kernel's are counted too, frame 0 never.
        assert_eq!(plan.physical_pages(), 0x9E + (0xBFFE0 - 0x100));
        assert_eq!(
            plan.clone()
                .withholding(Pfn::new(0x1000)..Pfn::new(0x2000))
                .physical_pages(),
            plan.physical_pages()
        );
        let fallback = upper(31 * 1024);
        assert_eq!(
            (fallback.frames_end(), fallback.physical_pages()),
            (Pfn::new(0x2000), 0x1F00)
        );
    }

    /// The highest run of frames the plan releases below a limit: cut at the limit, past withheld
    /// spans and reservations, none when no run is long enough.
    #[test]
    fn the_highest_released_run_is_cut_at_the_limit() {
        let plan = plan(&FOUR_GIB);
        assert_eq!(
            plan.highest_released(16, Pfn::new(u32::MAX)),
            Some(phys::frame_run(0xBFFD0..0xBFFE0))
        );
        assert_eq!(
            plan.highest_released(4, Pfn::new(0x1000)),
            Some(phys::frame_run(0xFFC..0x1000))
        );
        assert_eq!(
            plan.highest_released(0x100, Pfn::new(0x200)),
            None,
            "the kernel's frames"
        );
        assert_eq!(
            plan.highest_released(0x9E, Pfn::new(0x100)),
            Some(phys::frame_run(1..0x9F))
        );
        assert_eq!(plan.highest_released(0x9F, Pfn::new(0x100)), None);
        let plan = plan.withholding(Pfn::new(0xBFF00)..Pfn::new(0xBFFE0));
        assert_eq!(
            plan.highest_released(16, Pfn::new(u32::MAX)),
            Some(phys::frame_run(0xBFEF0..0xBFF00))
        );
    }

    /// The frame database is placed from the plan alone: one entry per frame up to the highest
    /// usable one, its entries at the top of memory, its tables at the top of the kernel image
    /// window, each a run the plan releases and neither overlapping the other.
    #[test]
    fn the_frame_database_is_placed_from_the_plan() {
        let plan = plan(&FOUR_GIB);
        let placement = DatabasePlacement::new(&plan).unwrap();
        // 0xBFFE0 entries of 28 bytes: 5376 pages, six tables.
        assert_eq!(DatabasePlacement::pages(Pfn::new(0xBFFE0)), 5376);
        assert_eq!(
            placement,
            DatabasePlacement {
                frames: Pfn::new(0xBFFE0),
                storage: Pfn::new(0xBFFE0 - 5376)..Pfn::new(0xBFFE0),
                tables: Pfn::new(0xFFA)..Pfn::new(0x1000),
            }
        );
        let placed = plan
            .withholding(placement.tables.clone())
            .withholding(placement.storage.clone());
        assert!(phys::frames(placement.storage.clone()).all(|frame| !placed.releases(frame)));
        assert!(phys::frames(placement.tables.clone()).all(|frame| !placed.releases(frame)));

        // 256 MiB as the test boots give it: 447 pages, one table.
        let map = [
            run(0, 0x9_FC00, MEMORY_AVAILABLE),
            run(0x10_0000, 0xFDE_0000, MEMORY_AVAILABLE),
            run(0xFEE_0000, 0x2_0000, 2),
        ];
        let placement = DatabasePlacement::new(&super::tests::plan(&map)).unwrap();
        assert_eq!(placement.frames, Pfn::new(0xFEE0));
        assert_eq!(placement.storage, phys::frame_run(0xFEE0 - 447..0xFEE0));
        assert_eq!(placement.tables, phys::frame_run(0xFFF..0x1000));

        // The largest database fits its region: every frame below 4 GiB.
        assert!(
            DatabasePlacement::pages(Pfn::new(PHYSICAL_FRAME_LIMIT as u32)) as usize
                <= FRAME_DATABASE.entries * PT_ENTRIES
        );
        // Nothing usable: no database.
        let nothing = [run(0, 0x1000, MEMORY_AVAILABLE)];
        assert_eq!(DatabasePlacement::new(&super::tests::plan(&nothing)), None);
    }

    /// A withheld span's frames are kept as the kernel's are; the frames around it are released,
    /// and a run over it is not reservable.
    #[test]
    fn the_plan_withholds_a_span() {
        let map = [run(0, 0x80_0000, MEMORY_AVAILABLE)];
        let plan = plan(&map).withholding(phys::frame_run(0x400..0x501));
        assert!(plan.releases(Pfn::new(0x3FF)));
        assert!(!plan.releases(Pfn::new(0x400)) && !plan.releases(Pfn::new(0x500)));
        assert!(plan.releases(Pfn::new(0x501)));
        assert!(!plan.reserves(Pfn::new(0x3FF)..Pfn::new(0x401)));
        assert!(
            !plan.releases(Pfn::new(0x100)),
            "the kernel's are still withheld"
        );
    }

    /// The trampoline's run is reservable only when the map lists all of it as available, nothing
    /// reserves any of it, and the kernel holds none of it; never under the fallback.
    #[test]
    fn the_run_is_reservable_only_when_the_map_frees_all_of_it() {
        let trampoline = phys::frame_run(0x90..0x9B);
        let low = run(0, 0x9_FC00, MEMORY_AVAILABLE);
        assert!(plan(&[low]).reserves(trampoline.clone()));
        assert!(!plan(&[low, run(0x9_5000, 0x10, 2)]).reserves(trampoline.clone()));
        assert!(!plan(&[run(0, 0x9_A000, MEMORY_AVAILABLE)]).reserves(trampoline.clone()));
        assert!(!plan(&[run(0, 0x40_0000, MEMORY_AVAILABLE)])
            .reserves(Pfn::new(0x100)..Pfn::new(0x10B)));
        assert!(!upper(4096).reserves(trampoline));
    }

    /// A base within a page of the top of the 64-bit space rounds up past it: no frames, no
    /// overflow (and no wrap to frame 0).
    #[test]
    fn a_base_near_the_top_of_the_address_space_yields_nothing() {
        assert!(usable_frames_in(0xFFFF_FFFF_FFFF_F001, 1, MAX_FRAMES).is_none());
        assert!(usable_frames_in(u64::MAX - 10, 5, MAX_FRAMES).is_none());
    }

    /// Reservations win over available runs: a frame either kind covers is reserved; partial
    /// coverage counts; empty runs and available runs reserve nothing.
    #[test]
    fn reserved_runs_cover_the_frames_they_touch() {
        let map = [
            run(0x10_0000, 0x10_0000, MEMORY_AVAILABLE),
            run(0x10_8000, 0x1000, 2),
            run(0x11_0800, 0x10, 3),
            run(0x12_0000, 0, 2),
        ];
        assert!(!frame_is_reserved(&map, Pfn::new(0x100)));
        assert!(frame_is_reserved(&map, Pfn::new(0x108)));
        assert!(!frame_is_reserved(&map, Pfn::new(0x109)));
        assert!(frame_is_reserved(&map, Pfn::new(0x110)));
        assert!(!frame_is_reserved(&map, Pfn::new(0x120)));
    }

    /// Available runs become whole frames: the base rounded up, the end down and clamped to the
    /// table's capacity, frame 0 never handed out, nothing for degenerate runs.
    #[test]
    fn available_runs_become_whole_frames() {
        let range = |first, count| {
            Some(UsableRange {
                first: Pfn::new(first),
                count,
            })
        };
        assert_eq!(usable_frames_in(0x2000, 0x3000, MAX_FRAMES), range(2, 3));
        assert_eq!(usable_frames_in(0x2FFF, 0x1002, MAX_FRAMES), range(3, 1));
        assert_eq!(usable_frames_in(0, 0x9000, MAX_FRAMES), range(1, 8));
        assert_eq!(usable_frames_in(0x10_0000, 0x10_0000, 300), range(256, 44));
        assert!(usable_frames_in(0x2000, 0, MAX_FRAMES).is_none());
        assert!(usable_frames_in(0x2F00, 0x100, MAX_FRAMES).is_none());
        assert!(usable_frames_in(0x1_0000_0000, 0x1000, MAX_FRAMES).is_none());
        assert!(usable_frames_in(u64::MAX, 2, MAX_FRAMES).is_none());
        let map = [
            run(0, 0x9FC00, MEMORY_AVAILABLE),
            run(0x9FC00, 0x6400, 2),
            run(0x100000, 0x1000, MEMORY_AVAILABLE),
        ];
        assert_eq!(
            usable_ranges(&map, MAX_FRAMES).collect::<Vec<_>>(),
            [range(1, 158).unwrap(), range(256, 1).unwrap()]
        );
        assert_eq!(usable_ranges(&[], MAX_FRAMES).count(), 0);
    }
}
