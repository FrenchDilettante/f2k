//! Paging: the kernel window and the runtime user mappings.
//!
//! 32-bit x86 two-level paging, 4 KiB pages. The kernel half's regions are laid out in
//! [`crate::mem::layout`]. The kernel's image is linked at [`layout::NTOSKRNL_BASE`] and runs
//! there. The boot directory maps:
//!
//! - `[0, 16 MiB)`: physical identity, the boot transition window (the boot loader, the Multiboot
//!   info) until [`teardown_low_identity`] removes it;
//! - `[KERNEL_BASE, KERNEL_BASE + 16 MiB)`: the kernel image window ([`layout::KERNEL_IMAGE`]) over
//!   physical `[0, 16 MiB)`.
//!
//! Two directories carry that picture in turn. The boot loader (`kernel/loader`) builds the first
//! in its own memory before it enters the kernel. As soon as the frame database exists,
//! [`install_boot_directory`] builds the same directory and tables in frames of the kernel's own
//! ([`BootTables`]) and switches to it; the loader's are never walked again, so the processor's
//! accessed and dirty bits land only in tables the kernel owns outright, and the loader's memory
//! can be given back ([`crate::mem::bootmem`]). Everything below `KERNEL_BASE` is unmapped after
//! the teardown; user pages and their tables are created at runtime ([`init_frame`],
//! [`set_user_pte`]). The user entries' only writer is the address-space manager
//! ([`crate::mem::vm`]): the raw entry access here serves it alone.

mod address_space;
mod boot;
mod directories;
#[cfg(target_arch = "x86")]
mod frames;
mod gate_stacks;
mod geometry;
#[cfg(target_arch = "x86")]
mod kernel_maps;
#[cfg(target_arch = "x86")]
mod scratch;
#[cfg(target_arch = "x86")]
pub(super) mod self_map;

#[cfg(target_arch = "x86")]
pub use address_space::*;
#[cfg(target_arch = "x86")]
pub use boot::*;
pub use directories::*;
#[cfg(target_arch = "x86")]
pub use frames::*;
pub use gate_stacks::*;
pub use geometry::*;
#[cfg(target_arch = "x86")]
pub use kernel_maps::*;
#[cfg(target_arch = "x86")]
pub use scratch::*;

use super::layout;
use super::phys::PhysAddr;
#[cfg(target_arch = "x86")]
use super::pte::{self, EntryWord, Pte};
#[cfg(target_arch = "x86")]
use super::{tlb, tlb::Reach, with_database, Parts};

/// Virtual base of kernel space (user space is the low 2 GiB): the kernel image window's start.
pub const KERNEL_BASE: u32 = layout::KERNEL_IMAGE.start;

/// Physical load address of the boot loader, 1 MiB: the start of its memory, in the kernel image
/// window's entry span, which the kernel keeps until it no longer pages through the loader's
/// tables.
pub const LOADER_PHYS_BASE: PhysAddr = PhysAddr::new(0x0010_0000);

/// The current directory's page-table entry for user address `vaddr`, raw (present or not); 0 when
/// its window has no table. The entry is the active process's (see [`self_map`]).
#[cfg(target_arch = "x86")]
pub fn user_pte(vaddr: u32) -> EntryWord {
    assert!(
        vaddr < KERNEL_BASE,
        "user entries live below the kernel window"
    );
    self_map::pte(vaddr).map_or(0, Pte::raw)
}

/// Write the current directory's page-table entry for user address `vaddr` — any value, present or
/// not (the address-space manager keeps committed but inaccessible pages as non-present entries
/// that still name their frame) — and flush it. The window's table is allocated on first use. The
/// address-space manager is the only writer of user windows.
///
/// # Panics
///
/// Unaligned or kernel-window `vaddr`.
#[cfg(target_arch = "x86")]
pub fn set_user_pte(vaddr: u32, entry: EntryWord) {
    assert!(
        vaddr.is_multiple_of(PAGE_SIZE),
        "user address not page-aligned"
    );
    assert!(
        vaddr < KERNEL_BASE,
        "user entries live below the kernel window"
    );
    let window = directory_index(vaddr);
    if !self_map::pde(window).present() {
        if entry == 0 {
            return;
        }
        // Quirk: the table is zeroed while it is still unreachable — present garbage entries must
        // never become speculatively walkable. A user window must be traversable by ring 3; the
        // per-page user/supervisor and read/write bits decide the rest.
        let table_phys = with_database(|database| {
            let Parts {
                frames, scratch, ..
            } = database.parts();
            new_table_in(frames, scratch)
        });
        self_map::set_pde(window, Pte::user_page(table_phys, pte::WRITE));
    }
    self_map::set_pte(vaddr, Pte::from_raw(entry));
    tlb::flush_single(vaddr, Reach::AllProcessors);
}
