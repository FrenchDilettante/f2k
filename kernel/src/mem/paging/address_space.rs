//! Per-process address spaces.
//!
//! A process owns a page-directory frame. Creation inherits the kernel half from the current
//! directory (every kernel-half table is shared, so the kernel stays mapped wherever CR3 points),
//! zeroes the user half, points the self-map entry at the new directory and installs the shared
//! scratch table, all through the scratch window: the new self-map is unreachable until CR3 loads
//! it. Activation is one CR3 load, which is also the full TLB flush (no F2K mapping is global).

#[cfg(target_arch = "x86")]
use core::arch::asm;
#[cfg(target_arch = "x86")]
use core::sync::atomic::Ordering;

#[cfg(target_arch = "x86")]
use super::frames::allocate_in;
#[cfg(target_arch = "x86")]
use super::kernel_maps::KERNEL_HALF_FROZEN;
#[cfg(target_arch = "x86")]
use super::{
    assemble_process_directory,
    boot_directory_phys,
    scratch_table_phys,
    self_map,
    try_allocate_frame,
    ScratchWindow,
    PT_ENTRIES,
};
#[cfg(target_arch = "x86")]
use crate::mem::frame::FrameDb;
use crate::mem::phys::{PhysAddr, PhysWord};
#[cfg(target_arch = "x86")]
use crate::mem::pte::EntryWord;
#[cfg(target_arch = "x86")]
use crate::mem::{with_database, Parts};

/// The value CR3 takes for a directory at `dir_phys`: the address bits only, so a sloppy caller's
/// low flag bits cannot leak into the load. CR3 is a 32-bit register whatever an entry's width (a
/// PAE mode's holds its directory-pointer table's address, below 4 GiB): a wider physical address
/// stops compiling here, the place to choose the table.
pub const fn directory_cr3(dir_phys: PhysAddr) -> u32 {
    dir_phys.pfn().addr().get()
}

/// The directory a CR3 value `cr3` loads: its address bits, the flag bits dropped.
pub const fn cr3_directory(cr3: u32) -> PhysAddr {
    PhysAddr::new(cr3 as PhysWord).pfn().addr()
}

/// Create a fresh process address space and return its directory's physical address. The directory
/// inherits the current address space's kernel half; it is not active until the caller loads it
/// with [`activate_address_space`].
///
/// # Panics
///
/// The frame database is empty (allocation happens before anything is written, so nothing is left
/// half-built).
#[cfg(target_arch = "x86")]
pub fn create_address_space() -> PhysAddr {
    let dir_phys = with_database(|database| {
        let Parts {
            frames,
            scratch,
            directories,
            ..
        } = database.parts();
        // The kernel half is copied from the current directory: the master or a linked one, which
        // every table made on demand reached (a retired one could miss a later table, a kernel
        // stack's among them, and the new directory with it).
        // Checked in debug builds only: the check maps the directory through the scratch window,
        // which a `debug_assert!` argument may not (a release build compiles it out).
        if cfg!(debug_assertions) {
            let current = current_directory_phys();
            let linked = current == boot_directory_phys()
                || directories.is_linked(
                    &mut Live {
                        frames: &mut *frames,
                        scratch: &mut *scratch,
                    },
                    current,
                );
            assert!(
                linked,
                "a directory copied from one no kernel table reaches"
            );
        }
        // Allocated first: exhaustion fails before any write.
        let dir_phys = allocate_in(frames);
        // The directory is assembled in its own frame, through the scratch window: every entry is
        // written (user half zero, kernel half copied, both special entries set), so no separate
        // zeroing pass is needed. The base directory's kernel half is read through the current
        // directory's view of itself.
        assemble_process_directory(
            scratch.map_words(dir_phys),
            dir_phys,
            scratch_table_phys(),
            |i| self_map::pde(i).raw(),
        );
        // Linked in the same borrow as the copy: a kernel table made on demand from here on is
        // installed in it too, and none made before is missing from the copy.
        directories.link(&mut Live { frames, scratch }, dir_phys);
        // From here on, a kernel-half table created in one directory would be missing from this
        // one: frozen under the lock the table's creation checks it under.
        KERNEL_HALF_FROZEN.store(true, Ordering::Relaxed);
        dir_phys
    });
    dir_phys
}

/// Make the directory at `dir_phys` the current address space: one CR3 load. The load itself
/// invalidates every non-global TLB entry (no F2K mapping is global), so the switch is also the
/// flush — no other TLB action belongs here.
///
/// # Safety
///
/// `dir_phys` is a live page directory this kernel built: the boot directory, or one
/// [`create_address_space`] made and [`retire_address_space`] has not retired. It maps the kernel
/// half as every directory does, so execution continues on a mapped kernel window, and the caller
/// keeps it alive (its frame not given back) while it is loaded.
#[cfg(target_arch = "x86")]
pub unsafe fn activate_address_space(dir_phys: PhysAddr) {
    let cr3 = directory_cr3(dir_phys);
    // SAFETY: the caller's contract: a live directory mapping the kernel half (`directory_cr3`
    // keeps only the address bits).
    unsafe {
        asm!("mov cr3, {cr3}", cr3 = in(reg) cr3, options(nostack, preserves_flags));
    }
}

/// Take the directory at `dir_phys` out of the list of live directories, before its frame goes
/// back: no kernel table made on demand is installed in it any more. Its address space must never
/// be loaded again (a process's at its teardown, or a start refused before its first mapping).
///
/// # Panics
///
/// The directory is not live (made by [`create_address_space`] and not retired yet).
#[cfg(target_arch = "x86")]
pub fn retire_address_space(dir_phys: PhysAddr) {
    with_database(|database| {
        let Parts {
            frames,
            scratch,
            directories,
            ..
        } = database.parts();
        directories.unlink(&mut Live { frames, scratch }, dir_phys);
    });
}

/// Make sure every page table of the kernel addresses `range`, in a region whose tables are made on
/// demand ([`crate::mem::ktables::ON_DEMAND`]), exists in every address space: a missing one is
/// made from `frames`, zeroed through `scratch`, and installed in the master directory (the boot
/// directory) and every live process directory before this returns. The interface a region grows
/// through, whatever the entries' format: a PAE build implements it over its own.
///
/// # Errors
///
/// No frame is left for a table: what was made is installed everywhere and kept.
#[cfg(target_arch = "x86")]
pub fn ensure_kernel_tables(
    frames: &mut FrameDb,
    scratch: &mut ScratchWindow,
    directories: &mut crate::mem::ktables::DirectoryList,
    range: core::ops::Range<u32>,
) -> Result<(), crate::mem::ktables::NoTable> {
    directories.ensure(&mut Live { frames, scratch }, boot_directory_phys(), range)
}

/// The page tables made on demand ([`ensure_kernel_tables`]): frames the kernel keeps for good,
/// which the teardown audit counts beside the free ones.
#[cfg(target_arch = "x86")]
pub fn kernel_table_frames() -> u32 {
    with_database(|database| database.directories.tables_made())
}

/// Whether every live directory holds the master's tables of the on-demand regions (the pool's
/// diagnostic's check).
#[cfg(all(target_arch = "x86", feature = "test-hooks"))]
pub fn directories_in_step() -> bool {
    with_database(|database| {
        let Parts {
            frames,
            scratch,
            directories,
            ..
        } = database.parts();
        directories.in_step(&mut Live { frames, scratch }, boot_directory_phys())
    })
}

/// How many process directories are live.
#[cfg(all(target_arch = "x86", feature = "test-hooks"))]
pub fn live_directories() -> u32 {
    with_database(|database| database.directories.live())
}

/// The machine as the on-demand install sees it ([`crate::mem::ktables::Directories`]):
/// directories read and written through the scratch window, tables from the frame database.
#[cfg(target_arch = "x86")]
struct Live<'a> {
    frames: &'a mut FrameDb,
    scratch: &'a mut ScratchWindow,
}

#[cfg(target_arch = "x86")]
impl crate::mem::ktables::Directories for Live<'_> {
    fn with_directory<R>(
        &mut self,
        dir: PhysAddr,
        step: impl FnOnce(&mut [EntryWord; PT_ENTRIES]) -> R,
    ) -> R {
        // A directory entry going from not present to present needs no flush: the processor
        // caches no entry that is not present.
        step(self.scratch.map_words(dir))
    }

    fn new_table(&mut self) -> Option<PhysAddr> {
        let table = try_allocate_frame(self.frames)?;
        self.scratch.init_frame(table, 0, &[]);
        Some(table)
    }
}

/// The current directory's physical address (CR3's frame).
#[cfg(target_arch = "x86")]
pub fn current_directory_phys() -> PhysAddr {
    let cr3: u32;
    // SAFETY: reading CR3 changes nothing.
    unsafe { asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags)) };
    cr3_directory(cr3)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The CR3 value is the directory's address bits only: low flag bits from a sloppy caller must
    /// not reach the load.
    #[test]
    fn directory_cr3_masks_the_flag_bits() {
        assert_eq!(directory_cr3(PhysAddr::new(0x0090_0000)), 0x0090_0000);
        assert_eq!(directory_cr3(PhysAddr::new(0x0090_0007)), 0x0090_0000);
        assert_eq!(directory_cr3(PhysAddr::new(0xFFFF_F005)), 0xFFFF_F000);
        assert_eq!(directory_cr3(PhysAddr::new(0)), 0);
    }
}
