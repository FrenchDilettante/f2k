//! The current directory's entries and page tables, reached through its self-map: the directory
//! maps itself at [`SELF_MAP_SLOT`], so its entry `i` sits at [`self_map_pde`] and the page-table
//! entry for `va` at [`self_map_pte`], both in the **current** directory (CR3's). The processor
//! sets accessed and dirty bits in these entries during ordinary memory traffic, so every access is
//! volatile.
//!
//! Every directory holds the self-map from its construction: the boot's ([`BootTables`],
//! [`install_boot_directory`]) and each process's ([`assemble_process_directory`]). The writers own
//! the entries they write: the address-space manager ([`crate::mem::vm`]) its process's user
//! windows; the boot, and steps under the memory manager's database (the kernel stacks, the scratch
//! window), the kernel half's.

use super::{directory_index, self_map_pde, self_map_pte, EntryWord, Pte, PT_ENTRIES};

/// Where directory entry `window` sits, on the directory's view of itself.
fn directory_slot(window: usize) -> *mut EntryWord {
    assert!(window < PT_ENTRIES, "directory index past the directory");
    self_map_pde(window) as *mut EntryWord
}

/// Where the page-table entry for `va` sits, in its window's table through the self-map window.
fn table_slot(va: u32) -> *mut EntryWord {
    self_map_pte(va) as *mut EntryWord
}

/// The current directory's entry `window`.
pub fn pde(window: usize) -> Pte {
    // SAFETY: the self-map is installed in every directory (see the module notes), so the
    // directory's view page is mapped, and the slot lies on it (the index is checked).
    Pte::from_raw(unsafe { directory_slot(window).read_volatile() })
}

/// Set the current directory's entry `window`.
pub fn set_pde(window: usize, entry: Pte) {
    // SAFETY: as in `pde`; the caller owns the entry (see the module notes).
    unsafe { directory_slot(window).write_volatile(entry.raw()) }
}

/// The current directory's page-table entry for `va`; none when `va`'s window has no table.
pub fn pte(va: u32) -> Option<Pte> {
    if !pde(directory_index(va)).present() {
        return None;
    }
    // SAFETY: the window's table is present, so the self-map window maps it, and the slot is
    // the address's entry in it.
    Some(Pte::from_raw(unsafe { table_slot(va).read_volatile() }))
}

/// Set the current directory's page-table entry for `va`.
///
/// # Panics
///
/// `va`'s window has no table.
pub fn set_pte(va: u32, entry: Pte) {
    assert!(
        pde(directory_index(va)).present(),
        "a page-table entry set in a window with no table"
    );
    // SAFETY: as in `pte`; the caller owns the entry (see the module notes).
    unsafe { table_slot(va).write_volatile(entry.raw()) }
}
