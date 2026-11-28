//! The kernel half's page maps: the boot-made tables of the shared regions, and the kernel pages
//! mapped and unmapped in the shared tables (the boot's, the nonpaged pool's, the framebuffer's,
//! device registers').

use core::sync::atomic::{AtomicBool, Ordering};

use super::frames::new_table_in;
use super::{
    directory_index,
    self_map,
    ScratchWindow,
    KERNEL_BASE,
    PAGE_SIZE,
    SCRATCH_SLOT,
    SELF_MAP_SLOT,
};
use crate::mem::frame::FrameDb;
use crate::mem::layout;
use crate::mem::phys::PhysAddr;
use crate::mem::pte::Pte;
use crate::mem::{kmap, with_database, Parts};

/// Make the framebuffer region's page tables, shared by every address space like the MMIO region's:
/// the display's linear framebuffer is mapped into them when the graphics mode is set (its frames
/// come from the VBE mode information, not from here).
#[cfg(target_arch = "x86")]
pub fn init_framebuffer_tables() {
    assert!(
        !KERNEL_HALF_FROZEN.load(Ordering::Relaxed),
        "the framebuffer's tables made after the first process directory"
    );
    with_database(|database| {
        let Parts {
            frames, scratch, ..
        } = database.parts();
        for window in layout::FRAMEBUFFER.first_entry()..layout::FRAMEBUFFER.end_entry() {
            install_kernel_table(window, new_table_in(frames, scratch));
        }
    });
}

/// Make the MMIO region's page tables, once, at boot, as [`init_framebuffer_tables`] makes the
/// framebuffer's: zeroed frames installed in the boot directory, which every process directory
/// inherits, so a device range mapped in them ([`map_mmio_page`]) is mapped in every address space.
/// They are never released.
#[cfg(target_arch = "x86")]
pub fn init_mmio_tables() {
    assert!(
        !KERNEL_HALF_FROZEN.load(Ordering::Relaxed),
        "the MMIO region's tables made after the first process directory"
    );
    with_database(|database| {
        let Parts {
            frames, scratch, ..
        } = database.parts();
        for window in layout::MMIO.first_entry()..layout::MMIO.end_entry() {
            install_kernel_table(window, new_table_in(frames, scratch));
        }
    });
}

/// Make the modules region's page tables, once, at boot, as [`init_framebuffer_tables`] makes the
/// framebuffer's: zeroed frames installed in the boot directory, which every process directory
/// inherits, so a driver image mapped in them ([`crate::dev::loader`]) is mapped in every address
/// space. They are never released.
#[cfg(target_arch = "x86")]
pub fn init_module_tables() {
    assert!(
        !KERNEL_HALF_FROZEN.load(Ordering::Relaxed),
        "the modules region's tables made after the first process directory"
    );
    with_database(|database| {
        let Parts {
            frames, scratch, ..
        } = database.parts();
        for window in layout::MODULES.first_entry()..layout::MODULES.end_entry() {
            install_kernel_table(window, new_table_in(frames, scratch));
        }
    });
}

/// Point the current directory's entry `window` at the page table `table_phys`: present, writable,
/// supervisor, not global. Nothing maps through the entry before it is written.
///
/// # Panics
///
/// The entry is already present.
#[cfg(target_arch = "x86")]
fn install_kernel_table(window: usize, table_phys: PhysAddr) {
    assert!(
        !self_map::pde(window).present(),
        "kernel-half table already installed"
    );
    self_map::set_pde(window, Pte::kernel_rw(table_phys));
}

/// Set once the first process directory is assembled: from then on every directory holds its own
/// copy of the kernel-half directory entries, so a table [`map_kernel_page`] created would be
/// missing from the others. The kernel half's tables are made at boot (the shared data page's, the
/// framebuffer's, the MMIO and modules regions'), except the on-demand regions' (the kernel
/// stacks', the nonpaged pool's), which [`ensure_kernel_tables`] installs in every directory.
#[cfg(target_arch = "x86")]
pub(super) static KERNEL_HALF_FROZEN: AtomicBool = AtomicBool::new(false);

/// Map `vaddr` to `frame_phys` for the kernel only: present, writable, supervisor. The window's
/// table is allocated on first use, which only the boot may do; every kernel-half table is shared
/// by every directory, so the mapping lands in all of them. The bridge to [`map_kernel_page_in`]
/// for code that does not hold the memory manager's database: the boot's.
///
/// # Panics
///
/// As [`map_kernel_page_in`].
#[cfg(target_arch = "x86")]
pub fn map_kernel_page(vaddr: u32, frame_phys: PhysAddr) {
    with_database(|database| {
        let Parts {
            frames, scratch, ..
        } = database.parts();
        map_kernel_page_in(frames, scratch, vaddr, frame_phys);
    });
}

/// [`map_kernel_page`]'s work, on the frame database and the scratch window the caller holds (a
/// new table's frame comes from them).
///
/// Past the boot, the kernel windows change only here and in [`unmap_kernel_page`] (thread stacks
/// through [`map_gate_pages`] and [`unmap_gate_pages`], pool pages through [`map_pool_page`] and
/// [`unmap_pool_page`]), each under the PFN lock (the database's borrow), which makes the check and
/// the store one step ([`kmap`]). Only the boot creates a table here (the frozen-half assertion);
/// the on-demand regions' tables are made by [`ensure_kernel_tables`] alone, before their pages are
/// mapped.
///
/// # Panics
///
/// Unaligned `vaddr`/`frame_phys`, `vaddr` outside the kernel half, `vaddr` in a window the
/// kernel owns for other purposes (the static kernel image window, the self-map, the scratch
/// window), `vaddr` already mapped, or a window whose table would be created after the first
/// process directory (see [`KERNEL_HALF_FROZEN`]).
#[cfg(target_arch = "x86")]
pub(super) fn map_kernel_page_in(
    frames: &mut FrameDb,
    scratch: &mut ScratchWindow,
    vaddr: u32,
    frame_phys: PhysAddr,
) {
    assert!(frame_phys.is_page_aligned(), "frame not page-aligned");
    map_kernel_page_pte_in(frames, scratch, vaddr, Pte::kernel_rw(frame_phys));
}

/// [`map_kernel_page_in`]'s work with the entry to install given directly (uncached for the
/// framebuffer): the frame it names must be page-aligned.
#[cfg(target_arch = "x86")]
fn map_kernel_page_pte_in(
    frames: &mut FrameDb,
    scratch: &mut ScratchWindow,
    vaddr: u32,
    entry: Pte,
) {
    assert!(
        vaddr.is_multiple_of(PAGE_SIZE),
        "kernel address not page-aligned"
    );
    assert!(entry.frame().is_page_aligned(), "frame not page-aligned");
    let window = directory_index(vaddr);
    assert!(
        vaddr >= KERNEL_BASE,
        "kernel mappings live in the kernel half"
    );
    assert!(
        !layout::KERNEL_IMAGE.holds_entry(window),
        "kernel mapping collides with the static kernel image window"
    );
    assert!(
        window != SELF_MAP_SLOT && window != SCRATCH_SLOT,
        "kernel mapping collides with the runtime access windows"
    );

    if !self_map::pde(window).present() {
        assert!(
            !KERNEL_HALF_FROZEN.load(Ordering::Relaxed),
            "a kernel-half table created after the first process directory"
        );
        install_kernel_table(window, new_table_in(frames, scratch));
    }
    kmap::map(&mut kmap::Locked::new(frames), vaddr, entry);
}

/// Map the frame `frame_phys` at the kernel-half page `vaddr` with the caches disabled: the
/// display's framebuffer, whose writes must reach the device. Like [`map_kernel_page`] otherwise.
#[cfg(target_arch = "x86")]
pub fn map_kernel_page_uncached(vaddr: u32, frame_phys: PhysAddr) {
    with_database(|database| {
        let Parts {
            frames, scratch, ..
        } = database.parts();
        map_kernel_page_pte_in(frames, scratch, vaddr, Pte::kernel_rw_uncached(frame_phys));
    });
}

/// Map `bytes` of physical memory from `base_phys` into the framebuffer region
/// ([`layout::FRAMEBUFFER`]), uncached, starting at the region's first page; the region's tables
/// exist from boot, so this works in any address space. The region's virtual start is returned.
/// The size comes from the VBE mode information, so the page count is computed, never assumed.
///
/// # Panics
///
/// `base_phys` is not page-aligned, `bytes` is zero, the range runs past the region's end, or a
/// page of it is mapped already.
#[cfg(target_arch = "x86")]
pub fn map_framebuffer(base_phys: PhysAddr, bytes: u32) -> u32 {
    assert!(
        base_phys.is_page_aligned(),
        "framebuffer base not page-aligned"
    );
    assert!(bytes > 0, "an empty framebuffer");
    let pages = (bytes as u64).div_ceil(PAGE_SIZE as u64);
    assert!(
        pages * PAGE_SIZE as u64 <= layout::FRAMEBUFFER.size() as u64,
        "the framebuffer ({pages} pages) does not fit its region"
    );
    for page in 0..pages as u32 {
        map_kernel_page_uncached(
            layout::FRAMEBUFFER.start + page * PAGE_SIZE,
            base_phys.pfn().plus(page).addr(),
        );
    }
    layout::FRAMEBUFFER.start
}

/// Remove the kernel-half mapping at `vaddr` and flush it from every processor's TLB, returning
/// the frame it named, the caller's to release. The bridge to [`unmap_kernel_page_in`] for code
/// that does not hold the memory manager's database (a driver image's unload).
#[cfg(target_arch = "x86")]
pub fn unmap_kernel_page(vaddr: u32) -> PhysAddr {
    with_database(|database| unmap_kernel_page_in(database.frames(), vaddr))
}

/// [`unmap_kernel_page`]'s work, with the PFN lock held (`frames`, the database's borrow), under
/// which the check and the store are one step ([`kmap::unmap`]).
///
/// # Panics
///
/// The same window rules as [`map_kernel_page`], or nothing mapped at `vaddr`.
#[cfg(target_arch = "x86")]
pub(super) fn unmap_kernel_page_in(frames: &mut FrameDb, vaddr: u32) -> PhysAddr {
    assert!(
        vaddr.is_multiple_of(PAGE_SIZE),
        "kernel address not page-aligned"
    );
    let window = directory_index(vaddr);
    assert!(
        vaddr >= KERNEL_BASE,
        "kernel mappings live in the kernel half"
    );
    assert!(
        !layout::KERNEL_IMAGE.holds_entry(window),
        "kernel unmapping collides with the static kernel image window"
    );
    assert!(
        window != SELF_MAP_SLOT && window != SCRATCH_SLOT,
        "kernel unmapping collides with the runtime access windows"
    );

    kmap::unmap(&mut kmap::Locked::new(frames), vaddr)
}

/// Map the frame `frame_phys`, zeroed through `scratch` first, at the nonpaged pool's page
/// `vaddr` in the shared tables, so into every address space at once (supervisor-only).
///
/// # Panics
///
/// `vaddr` lies outside the pool's region, its window's table is not made yet
/// ([`ensure_kernel_tables`]), or it is mapped already.
#[cfg(target_arch = "x86")]
pub fn map_pool_page(
    frames: &mut FrameDb,
    scratch: &mut ScratchWindow,
    vaddr: u32,
    frame_phys: PhysAddr,
) {
    assert!(
        layout::NONPAGED_POOL.holds(vaddr),
        "a pool page outside the nonpaged pool"
    );
    assert!(
        self_map::pde(directory_index(vaddr)).present(),
        "a pool page mapped before its table is made (ensure_kernel_tables)"
    );
    scratch.init_frame(frame_phys, 0, &[]);
    map_kernel_page_in(frames, scratch, vaddr, frame_phys);
}

/// Unmap the nonpaged pool's page `vaddr` from the shared tables, so from every address space,
/// with the PFN lock held (`frames`): the frame it mapped, for the caller to release.
///
/// # Panics
///
/// `vaddr` lies outside the pool's region, or is not mapped.
#[cfg(target_arch = "x86")]
pub fn unmap_pool_page(frames: &mut FrameDb, vaddr: u32) -> PhysAddr {
    assert!(
        layout::NONPAGED_POOL.holds(vaddr),
        "a pool page outside the nonpaged pool"
    );
    unmap_kernel_page_in(frames, vaddr)
}

/// Map the physical page at `phys` (a device register range's page) at the MMIO region's page
/// `vaddr` in the shared tables, so into every address space at once (supervisor-only); uncached
/// (PCD) unless `cache_enable`. The frame is device memory already owned by the caller — no frame
/// is allocated or released here, only the entry. The bridge to [`map_mmio_page_in`].
///
/// # Panics
///
/// `vaddr` lies outside the MMIO region, is mapped already, or `phys` is not page-aligned.
#[cfg(target_arch = "x86")]
pub fn map_mmio_page(vaddr: u32, phys: PhysAddr, cache_enable: bool) {
    with_database(|database| {
        let Parts {
            frames, scratch, ..
        } = database.parts();
        map_mmio_page_in(frames, scratch, vaddr, phys, cache_enable);
    });
}

/// [`map_mmio_page`]'s work, on the parts the caller holds (a new table's frame would come from
/// them; the region's tables are made at boot, so none is needed in practice).
#[cfg(target_arch = "x86")]
pub fn map_mmio_page_in(
    frames: &mut FrameDb,
    scratch: &mut ScratchWindow,
    vaddr: u32,
    phys: PhysAddr,
    cache_enable: bool,
) {
    assert!(
        layout::MMIO.holds(vaddr),
        "an MMIO page outside the MMIO region"
    );
    let entry = if cache_enable {
        Pte::kernel_rw(phys)
    } else {
        Pte::kernel_rw_uncached(phys)
    };
    map_kernel_page_pte_in(frames, scratch, vaddr, entry);
}

/// Unmap the MMIO region's page `vaddr` from the shared tables, so from every address space; the
/// physical page it named (device memory, the caller's to keep). MmUnmapIoSpace's step
/// (`dma::unmap_io_space`).
///
/// # Panics
///
/// `vaddr` lies outside the MMIO region, or is not mapped.
#[cfg(target_arch = "x86")]
pub fn unmap_mmio_page(vaddr: u32) -> PhysAddr {
    assert!(
        layout::MMIO.holds(vaddr),
        "an MMIO page outside the MMIO region"
    );
    unmap_kernel_page(vaddr)
}

/// The physical address a kernel-half virtual address maps to, through the current directory's
/// page tables (the kernel half's tables are shared, so this is every directory's answer): the
/// bus address of the byte on this platform, where no IOMMU sits between the devices and memory
/// (identity). None when the address is not mapped present.
#[cfg(target_arch = "x86")]
pub fn translate_kernel_address(vaddr: u32) -> Option<PhysAddr> {
    assert!(vaddr >= KERNEL_BASE, "a user address has no kernel mapping");
    let pte = self_map::pte(vaddr)?;
    if !pte.present() {
        return None;
    }
    Some(pte.frame() + (vaddr & (PAGE_SIZE - 1)))
}
