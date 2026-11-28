//! The ring-0 gate stacks' window: per-thread slots in the kernel stack region, their pages mapped
//! and unmapped in the shared tables.

#[cfg(target_arch = "x86")]
use super::frames::allocate_in;
#[cfg(target_arch = "x86")]
use super::kernel_maps::{map_kernel_page_in, unmap_kernel_page_in};
use super::PAGE_SIZE;
#[cfg(target_arch = "x86")]
use super::{directory_index, self_map, ScratchWindow};
#[cfg(target_arch = "x86")]
use crate::mem::frame::FrameDb;
use crate::mem::layout;
#[cfg(target_arch = "x86")]
use crate::mem::phys::PhysAddr;
#[cfg(target_arch = "x86")]
use crate::mem::pte::Pte;

/// The ring-0 gate stacks' window: the kernel stack region ([`layout::KERNEL_STACKS`], entries
/// 656-767), its tables made on demand and installed in every directory
/// ([`ensure_kernel_tables`]), sub-allocated into per-thread slots numbered across the whole region
/// (one ledger for the system, [`crate::mem::kstacks`]), each a guard page plus the 32 KiB stack.
/// Slot 0's top is [`GATE_STACK_TOP`].
pub const GATE_STACK_WINDOW: u32 = layout::KERNEL_STACKS.start;

/// Gate stack pages, one frame each (32 KiB): room for the file system's walks under the debug
/// build's frames.
pub const GATE_STACK_PAGES: usize = 8;

/// A GUI thread's large stack: the slots of the run it spans (consecutive, the guard page of each
/// but the lowest free for the stack to grow into), and the pages it may grow to: 104 KiB, the
/// run's whole but its lowest guard page. Windows 2000's KERNEL_LARGE_STACK_SIZE is 60 KiB; F2K's
/// frames are larger than its win32k's, and 60 KiB holds 12 creations nested in each other's
/// WM_CREATE where the plan (and nestshow) asks for 20. It starts with [`GATE_STACK_PAGES`] mapped
/// at its top.
pub const LARGE_STACK_SLOTS: u32 = 3;

pub const LARGE_STACK_PAGES: usize = 26;

const _: () = assert!(
    LARGE_STACK_PAGES > GATE_STACK_PAGES
        && LARGE_STACK_PAGES as u32 * PAGE_SIZE < LARGE_STACK_SLOTS * GATE_SLOT_STRIDE
);

/// Slot 0's top, pinned by the layout tests (the switch installs every thread's top from its
/// record, so nothing else reads it).
#[cfg(test)]
pub const GATE_STACK_TOP: u32 = gate_slot_top(0);

/// One thread's slot: a guard page plus the stack pages.
pub const GATE_SLOT_STRIDE: u32 = ((GATE_STACK_PAGES + 1) as u32) * PAGE_SIZE;

/// How many slots the region (112 directory entries, 448 MiB) holds: the system's capacity for
/// kernel stacks, 12,743. A slot may straddle two of the region's page tables.
pub const GATE_SLOT_CAPACITY: usize = (layout::KERNEL_STACKS.size() / GATE_SLOT_STRIDE) as usize;

/// Slot `index`'s base: its guard page, never mapped.
pub const fn gate_slot_base(index: u32) -> u32 {
    GATE_STACK_WINDOW + index * GATE_SLOT_STRIDE
}

/// Slot `index`'s top: the owning thread's `esp0` / stack top.
pub const fn gate_slot_top(index: u32) -> u32 {
    gate_slot_base(index) + GATE_SLOT_STRIDE
}

/// Unmap the `count` gate-stack pages under `top` (a slot's top, or a large stack's) from the
/// shared tables, so from every address space, with the PFN lock held (`frames`): the inverse of
/// [`map_gate_pages`]. Each page is flushed from every processor's TLB ([`kmap::unmap`]). Returns
/// the frames that were mapped, the top page's first, for the owner to release. Never call it on
/// the stack the processor is running on.
///
/// # Panics
///
/// The pages lie outside the region, or one is not mapped.
#[cfg(target_arch = "x86")]
pub fn unmap_gate_pages(
    frames: &mut FrameDb,
    top: u32,
    count: usize,
) -> [PhysAddr; LARGE_STACK_PAGES] {
    assert!(
        count <= LARGE_STACK_PAGES
            && layout::KERNEL_STACKS.holds(top - (count as u32) * PAGE_SIZE)
            && top as u64 <= layout::KERNEL_STACKS.end(),
        "gate-stack pages outside the region"
    );
    let mut mapped = [PhysAddr::ZERO; LARGE_STACK_PAGES];
    for (i, slot) in mapped.iter_mut().enumerate().take(count) {
        *slot = unmap_kernel_page_in(frames, top - ((i + 1) as u32) * PAGE_SIZE);
    }
    mapped
}

/// Map gate-stack pages `from..to` under `top` (page `i` the one at `top - (i + 1)` pages) into the
/// shared tables, so into every address space at once: one frame per page from `frames`, zeroed
/// through `scratch`, supervisor-only, each recorded in `into[i]` for the owner thread to release
/// at its exit. A fresh stack maps from 0; a large one grows by mapping on.
///
/// # Panics
///
/// The pages lie outside the region, or their windows' tables are not made yet
/// ([`ensure_kernel_tables`], which the stack's creation calls for its slots' range first).
#[cfg(target_arch = "x86")]
pub fn map_gate_pages(
    frames: &mut FrameDb,
    scratch: &mut ScratchWindow,
    top: u32,
    from: usize,
    to: usize,
    into: &mut [PhysAddr; LARGE_STACK_PAGES],
) {
    assert!(
        to <= LARGE_STACK_PAGES
            && layout::KERNEL_STACKS.holds(top - (to as u32) * PAGE_SIZE)
            && top as u64 <= layout::KERNEL_STACKS.end(),
        "gate-stack pages outside the region"
    );
    assert!(
        kernel_tables_installed(top - (to as u32) * PAGE_SIZE..top),
        "a gate stack mapped before its tables are made (ensure_kernel_tables)"
    );
    for (i, slot) in into.iter_mut().enumerate().take(to).skip(from) {
        let frame = allocate_in(frames);
        scratch.init_frame(frame, 0, &[]);
        map_kernel_page_in(frames, scratch, top - ((i + 1) as u32) * PAGE_SIZE, frame);
        *slot = frame;
    }
}

/// Whether the current directory holds every table of the kernel addresses `range` (not empty).
#[cfg(target_arch = "x86")]
fn kernel_tables_installed(range: core::ops::Range<u32>) -> bool {
    (directory_index(range.start)..=directory_index(range.end - 1))
        .all(|window| self_map::pde(window).present())
}

/// Whether the `count` gate-stack pages under `top` are mapped in the current directory, as
/// [`map_gate_pages`] leaves them.
#[cfg(target_arch = "x86")]
pub fn gate_stack_mapped(top: u32, count: usize) -> bool {
    let present = |vaddr: u32| self_map::pte(vaddr).is_some_and(Pte::present);
    (1..=count as u32).all(|page| present(top - page * PAGE_SIZE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::paging::{SCRATCH_SLOT, SELF_MAP_SLOT};

    /// The gate stack window: the kernel stack region (entries 656-767, from 0xA4000000: clear of
    /// the image window and the runtime access slots), with an unmapped guard page at each slot's
    /// base and the 32 KiB stack above it — a gate-stack overflow faults into the guard instead of
    /// corrupting whatever lies below.
    #[test]
    fn gate_stack_window_layout() {
        assert_eq!(GATE_STACK_WINDOW, 0xA400_0000);
        assert_eq!((GATE_STACK_WINDOW >> 22) as usize, 656);
        assert_eq!(
            (GATE_STACK_WINDOW >> 22) as usize,
            layout::KERNEL_STACKS.first_entry()
        );
        assert!(!layout::KERNEL_IMAGE.holds(GATE_STACK_WINDOW));
        for reserved in [SELF_MAP_SLOT, SCRATCH_SLOT] {
            assert_ne!((GATE_STACK_WINDOW >> 22) as usize, reserved);
        }
        assert_eq!(GATE_STACK_PAGES, 8);
        assert_eq!(GATE_STACK_TOP, GATE_STACK_WINDOW + 9 * PAGE_SIZE);
        assert_eq!(GATE_STACK_TOP, 0xA400_9000);
        // The region's whole span is slots: the threads' only bound but memory.
        assert_eq!(GATE_SLOT_CAPACITY, 12_743);
        assert!(GATE_SLOT_CAPACITY < crate::sched::thread::NO_GATE_SLOT as usize);
        // Everything (guard + stack) stays inside the region.
        assert!(gate_slot_top(GATE_SLOT_CAPACITY as u32 - 1) as u64 <= layout::KERNEL_STACKS.end());
    }
}
