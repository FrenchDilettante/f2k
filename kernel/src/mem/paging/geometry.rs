//! The tables' geometry.
//!
//! How the tables divide an address, and where the self-map shows them: the one place that knows
//! a directory entry spans 4 MiB, a table holds 1024 entries of 4 bytes, and the self-map shows
//! window `i`'s table at `SELF_MAP_VA + i*4096`. Callers ask these instead of shifting by 22 or 12
//! and multiplying by 4; PAE (three levels, 512 entries of 8 bytes, 2 MiB per directory entry)
//! changes them here.

use super::KERNEL_BASE;
use crate::mem::layout;
use crate::mem::pte::EntryWord;

/// Page size (32-bit paging: 4 KiB).
pub const PAGE_SIZE: u32 = 4096;

/// The bytes one entry takes in a directory or a table: an [`EntryWord`] (32-bit paging: 4).
pub const ENTRY_BYTES: u32 = core::mem::size_of::<EntryWord>() as u32;

/// Page-table entries per table, and directory entries per directory: a page of [`EntryWord`]s
/// (32-bit paging: 1024).
pub const PT_ENTRIES: usize = (PAGE_SIZE / ENTRY_BYTES) as usize;

/// The directory entry (the 4 MiB window, [`layout::ENTRY_SPAN`]) mapping `va`.
pub const fn directory_index(va: u32) -> usize {
    (va / layout::ENTRY_SPAN) as usize
}

/// The entry mapping `va` in its window's page table.
#[cfg_attr(not(test), allow(dead_code))]
pub const fn table_index(va: u32) -> usize {
    (va / PAGE_SIZE) as usize % PT_ENTRIES
}

/// The first address directory entry `index` maps.
pub const fn window_start(index: usize) -> u32 {
    index as u32 * layout::ENTRY_SPAN
}

/// Where window `index`'s page table shows through the self-map ([`SELF_MAP_SLOT`]).
pub const fn self_map_table(index: usize) -> u32 {
    SELF_MAP_VA + index as u32 * PAGE_SIZE
}

/// Where the page-table entry mapping `va` sits through the self-map: in its window's table
/// ([`self_map_table`]), at its [`table_index`].
pub const fn self_map_pte(va: u32) -> u32 {
    SELF_MAP_VA + (va / PAGE_SIZE) * ENTRY_BYTES
}

/// Where directory entry `index` sits through the self-map: the directory doubles as the
/// self-map window's own table ([`DIRECTORY_ENTRY_VA`]).
pub const fn self_map_pde(index: usize) -> u32 {
    DIRECTORY_ENTRY_VA + index as u32 * ENTRY_BYTES
}

/// 4 KiB-aligned wrapper: CR3 and directory entries require page-aligned tables.
#[repr(align(4096))]
pub struct Aligned<T>(pub T);

// --- Runtime table access (user mappings) ---------------------------------
//
// Two directory entries give the kernel access to its own tables and to arbitrary frames, without a
// direct map of physical memory:
//
// - the self-map ([`SELF_MAP_SLOT`]): the directory maps itself, so directory entry i sits at
//   [`self_map_pde`] and window i's page table at [`self_map_table`];
// - the scratch table ([`SCRATCH_SLOT`]): entry 0 aliases whichever frame the kernel is
//   initializing, so fresh frames can be zeroed and written before they are mapped anywhere else.

/// Directory entry that maps the directory into its own window (NT-style: self-map at 0xC0000000,
/// [`layout::PAGE_TABLES`]).
pub const SELF_MAP_SLOT: usize = layout::PAGE_TABLES.first_entry();

/// Virtual address of the self-map's window: window 0's page table.
pub const SELF_MAP_VA: u32 = window_start(SELF_MAP_SLOT);

/// Directory entry that holds the scratch page table (NT-style: scratch/hyperspace at 0xC0400000,
/// [`layout::HYPERSPACE`]).
pub const SCRATCH_SLOT: usize = layout::HYPERSPACE.first_entry();

/// Virtual address of scratch entry 0: the one-page alias of the frame being initialized.
pub const SCRATCH_VA: u32 = window_start(SCRATCH_SLOT);

/// First directory entry of the kernel half (KERNEL_BASE's own window): entries below it belong to
/// user space.
pub const KERNEL_HALF_START: usize = directory_index(KERNEL_BASE);

/// Virtual address of directory entry 0 through the self-map's own window: the directory doubles as
/// window `SELF_MAP_SLOT`'s page table (its entry `SELF_MAP_SLOT` points at itself), so entry `i`
/// sits at [`self_map_pde`]`(i)`. Distinct from [`self_map_table`], which addresses any window's
/// page *table*.
pub const DIRECTORY_ENTRY_VA: u32 = self_map_table(SELF_MAP_SLOT);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::phys::PhysAddr;
    use crate::mem::pte::{Pte, PRESENT as PAGE_PRESENT, USER as PAGE_USER, WRITE as PAGE_WRITE};

    /// Independent bit check: entry bit 0 is present, bit 1 is R/W, bit 2 is user/supervisor. The
    /// constants must name exactly those.
    #[test]
    fn flag_bits_match_the_x86_entry_layout() {
        assert_eq!(PAGE_PRESENT, 1);
        assert_eq!(PAGE_WRITE, 1 << 1);
        assert_eq!(PAGE_USER, 1 << 2);
        // Read-only user page, the strictest mapping a user entry carries: present + user.
        assert_eq!(PAGE_PRESENT | PAGE_USER, 0x5);
        // Writable user page: present + R/W + user.
        assert_eq!(PAGE_PRESENT | PAGE_WRITE | PAGE_USER, 0x7);
    }

    /// The entry type builds the bits above: the kernel's entries present and writable without the
    /// user bit, a user entry present with it, and the frame read back from the address bits
    /// whether the entry is present or not.
    #[test]
    fn entries_carry_their_frame_and_flags() {
        let kernel = Pte::kernel_rw(PhysAddr::new(0x0090_0000));
        assert_eq!(kernel.raw(), 0x0090_0000 | PAGE_PRESENT | PAGE_WRITE);
        assert!(kernel.present());
        assert_eq!(kernel.frame(), PhysAddr::new(0x0090_0000));

        assert_eq!(
            Pte::user_page(PhysAddr::new(0x0050_0000), 0).raw(),
            0x0050_0005
        );
        assert_eq!(
            Pte::user_page(PhysAddr::new(0x0050_0000), PAGE_WRITE).raw(),
            0x0050_0007
        );

        let committed = Pte::from_raw(0x0070_0000 | PAGE_WRITE);
        assert!(!committed.present());
        assert_eq!(committed.frame(), PhysAddr::new(0x0070_0000));
        assert!(!Pte::EMPTY.present());
        assert_eq!(Pte::EMPTY.raw(), 0);
    }

    /// The self-map and scratch slots sit at the NT-style addresses (0xC0000000 and 0xC0400000,
    /// where Windows executables and tooling expect them), in the kernel half, distinct from the
    /// image window's entries (512-515) and from each other.
    #[test]
    fn runtime_access_slots_are_well_placed() {
        assert_eq!(SELF_MAP_SLOT, 768);
        assert_eq!(SCRATCH_SLOT, 769);
        assert_eq!(SELF_MAP_VA, 0xC000_0000);
        assert_eq!(SCRATCH_VA, 0xC040_0000);
        assert!(SELF_MAP_VA >= KERNEL_BASE);
        assert!(SCRATCH_VA > SELF_MAP_VA);
        for slot in [SELF_MAP_SLOT, SCRATCH_SLOT] {
            assert!(!layout::KERNEL_IMAGE.holds_entry(slot) && slot < PT_ENTRIES);
        }
    }

    /// Directory-entry arithmetic the runtime code relies on: SELF_MAP_VA + window*4096 addresses
    /// that window's page table, and DIRECTORY_ENTRY_VA + index*4 addresses a directory entry of
    /// the current directory.
    #[test]
    fn self_map_addresses_directory_and_tables() {
        for window in [0usize, 1, 2, 511, 512, 1021] {
            let table_va = SELF_MAP_VA + ((window as u32) << 12);
            assert_eq!(table_va, 0xC000_0000 + (window as u32) * 4096);
            // The table page stays inside the self-map's own 4 MiB.
            assert!(table_va >= SELF_MAP_VA);
            assert!(table_va < SELF_MAP_VA + (1 << 22));
        }
        assert_eq!(DIRECTORY_ENTRY_VA, 0xC030_0000);
        for index in [0usize, 512, 767, 1023] {
            let entry_va = DIRECTORY_ENTRY_VA + (index as u32) * 4;
            // The entry word stays on the directory's view page.
            assert!(entry_va >= DIRECTORY_ENTRY_VA);
            assert!(entry_va < DIRECTORY_ENTRY_VA + 4096);
        }
    }

    /// The tables' geometry, against the hand arithmetic of 32-bit paging: a directory entry
    /// spans 4 MiB (`va >> 22`), a table entry 4 KiB (`(va >> 12) & 0x3FF`), entries are words,
    /// and the self-map shows window `i`'s table at `0xC0000000 + i*4096`, entry `i` of the
    /// directory at `0xC0300000 + i*4` and the entry for `va` at `0xC0000000 + (va >> 12)*4`.
    #[test]
    fn the_geometry_is_32_bit_pagings() {
        assert_eq!((PT_ENTRIES, PAGE_SIZE, ENTRY_BYTES), (1024, 4096, 4));
        assert_eq!(layout::ENTRY_SPAN, 1 << 22);
        for va in [
            0,
            0xFFF,
            0x1000,
            0x0040_0000,
            0x7FFE_F123,
            0x8040_0000,
            0xC030_0C00,
            u32::MAX,
        ] {
            assert_eq!(directory_index(va), (va >> 22) as usize, "{va:#x}");
            assert_eq!(table_index(va), ((va >> 12) & 0x3FF) as usize, "{va:#x}");
            assert_eq!(window_start(directory_index(va)), va & !0x3F_FFFF);
            assert_eq!(self_map_pte(va), 0xC000_0000 + (va >> 12) * 4, "{va:#x}");
            // The entry lies in its window's table, at its index there.
            assert_eq!(
                self_map_pte(va),
                self_map_table(directory_index(va)) + table_index(va) as u32 * ENTRY_BYTES
            );
        }
        for index in [0, 1, 511, 512, 768, 1023] {
            assert_eq!(window_start(index), (index as u32) << 22);
            assert_eq!(self_map_table(index), 0xC000_0000 + (index as u32) * 4096);
            assert_eq!(self_map_pde(index), 0xC030_0000 + (index as u32) * 4);
            // A directory entry is the self-map window's table's entry for the window's start.
            assert_eq!(self_map_pde(index), self_map_pte(self_map_table(index)));
        }
        assert_eq!(
            window_start(PT_ENTRIES - 1) as u64 + layout::ENTRY_SPAN as u64,
            1 << 32
        );
    }

    /// The directory doubles as window 768's own page table (its self-map entry points at itself),
    /// so it is reachable at a second fixed window: directory entry i resolves at
    /// DIRECTORY_ENTRY_VA + i*4, which is how `create_address_space` reads the base and
    /// `set_user_pte` writes window entries — going through the self-map entry itself, never
    /// through user windows that may be unmapped.
    #[test]
    fn the_directory_is_reachable_through_its_own_window() {
        assert_eq!(
            DIRECTORY_ENTRY_VA,
            SELF_MAP_VA + ((SELF_MAP_SLOT as u32) << 12)
        );
        assert_eq!(DIRECTORY_ENTRY_VA, 0xC030_0000);
        assert_eq!(KERNEL_HALF_START, (KERNEL_BASE >> 22) as usize);
        assert_eq!(KERNEL_HALF_START, 512);
        // The view stays inside the self-map's 4 MiB, above the user window tables and below the
        // scratch window's tables.
        assert!(DIRECTORY_ENTRY_VA >= SELF_MAP_VA + (KERNEL_HALF_START as u32) * 4096);
        assert!(DIRECTORY_ENTRY_VA < SCRATCH_VA);
    }
}
