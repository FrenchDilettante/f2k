//! The boot's paging steps: the boot directory built in the kernel's own frames and switched to,
//! the frame database's tables, the low identity window's teardown (and the trampoline's runtime
//! re-install), and the scratch table's install.

use super::PAGE_SIZE;
#[cfg(target_arch = "x86")]
use super::{
    activate_address_space,
    current_directory_phys,
    self_map,
    BootTables,
    DatabaseTables,
    BOOT_TABLE_COUNT,
    KERNEL_BASE,
    PT_ENTRIES,
    SCRATCH_SLOT,
    SELF_MAP_SLOT,
};
use crate::mem::frame::{FrameDb, FrameHooks};
use crate::mem::layout;
use crate::mem::phys::{Pfn, PhysAddr};
#[cfg(target_arch = "x86")]
use crate::mem::pte::{EntryWord, Pte};
#[cfg(target_arch = "x86")]
use crate::mem::{tlb, tlb::Reach, with_database};

/// The boot directory and its tables, set once by [`install_boot_directory`].
#[cfg(target_arch = "x86")]
static BOOT_DIRECTORY: crate::sync::InitOnce<BootTables> = crate::sync::InitOnce::new();

/// The boot directory and its tables.
///
/// # Panics
///
/// Called before [`install_boot_directory`].
#[cfg(target_arch = "x86")]
fn boot_directory() -> &'static BootTables {
    BOOT_DIRECTORY.get()
}

/// The frames the kernel image window maps: physical `[0, 16 MiB)`, reachable at `KERNEL_BASE +
/// phys` from the boot loader's directory on.
const IMAGE_WINDOW_FRAMES: Pfn = Pfn::new(layout::KERNEL_IMAGE.size() / PAGE_SIZE);

/// Take the highest free frame below `limit` out of the frame database's free lists: a frame the
/// kernel image window maps (with `limit` its frame count), so it can be written before any runtime
/// access window exists. The highest first: the low frames serve the firmware and the real-mode
/// trampoline. Physical address; none when no frame below `limit` is free.
pub fn take_window_frame<H: FrameHooks>(frames: &mut FrameDb<H>, limit: Pfn) -> Option<PhysAddr> {
    let frame = crate::mem::phys::frames(Pfn::new(1)..limit)
        .rev()
        .find(|&frame| frames.entry(frame).state.has_color_chain())?;
    frames.take(frame);
    Some(frame.addr())
}

/// Build the boot directory and its tables in frames of their own and switch to it, once, right
/// after the frame database is built and before [`teardown_low_identity`]: the same picture the
/// boot loader set up ([`BootTables::fill_directory`]), so execution carries on unchanged, and from
/// here on the processor never walks the loader's tables again.
///
/// The frames are taken from the frame database below the kernel image window's end
/// ([`take_window_frame`]) and filled through that window, the one mapping that reaches them
/// before the self-map exists; they are never released. Once the directory is loaded, it is
/// reached only through the self-map.
///
/// # Panics
///
/// Called twice, or the window holds no free frame for a table.
#[cfg(target_arch = "x86")]
pub fn install_boot_directory() {
    let tables = with_database(|database| {
        let frames = database.frames();
        let mut tables = BootTables::allocate(|| {
            take_window_frame(frames, IMAGE_WINDOW_FRAMES)
                .expect("no free frame in the kernel image window for the boot tables")
        });
        tables.database = *FRAME_DATABASE_TABLES.get();
        fill_new_table(tables.directory, |directory| {
            tables.fill_directory(directory)
        });
        for (index, &table) in tables.identity.iter().enumerate() {
            fill_new_table(table, |table| BootTables::fill_identity(index, table));
        }
        fill_new_table(tables.scratch, |scratch| scratch.fill(0));
        tables
    });
    BOOT_DIRECTORY.set(tables);
    // SAFETY: the boot directory, just filled with the kernel half and the identity window; its
    // frame is the image window's, never given back.
    unsafe { activate_address_space(tables.directory) };
}

/// The frame database's tables, set once by [`map_frame_database`].
#[cfg(target_arch = "x86")]
static FRAME_DATABASE_TABLES: crate::sync::InitOnce<DatabaseTables> = crate::sync::InitOnce::new();

/// Map the frame database's storage, `storage` (consecutive frames), at the start of its region
/// ([`layout::FRAME_DATABASE`]) through the page tables in the consecutive frames `tables`, in the
/// boot loader's directory: once, before the frame database exists, so its frames come from the
/// boot's memory plan. The tables and the loader's directory lie in the kernel image window and are
/// written through it; [`install_boot_directory`]'s directory carries the same entries
/// ([`BootTables::database`]). Neither the tables nor the storage are ever released.
///
/// # Panics
///
/// Called twice, a table or the directory lies outside the kernel image window, or the storage
/// takes more than the tables map or the region holds.
#[cfg(target_arch = "x86")]
pub fn map_frame_database(tables: core::ops::Range<Pfn>, storage: core::ops::Range<Pfn>) {
    let count = tables.end - tables.start;
    assert!(
        count as usize <= layout::FRAME_DATABASE.entries
            && storage.end - storage.start <= count * PT_ENTRIES as u32,
        "the frame database outgrows its region or its tables"
    );
    let mapped = DatabaseTables {
        first: tables.start.addr(),
        count,
    };
    for index in 0..count {
        fill_new_table(mapped.table(index), |table| {
            DatabaseTables::fill_table(index, storage.clone(), table)
        });
    }
    let directory = current_directory_phys();
    assert!(
        directory.pfn() < IMAGE_WINDOW_FRAMES,
        "the boot loader's directory lies outside the kernel image window"
    );
    for index in 0..count {
        let entry = layout::FRAME_DATABASE.first_entry() + index as usize;
        let slot = ((KERNEL_BASE + directory.get()) as *mut EntryWord).wrapping_add(entry);
        // SAFETY: the loader's directory lies in the kernel image window (checked above), which
        // maps physical `[0, 16 MiB)` at `KERNEL_BASE + phys`; the entry is the directory's own
        // (index below 1024). The region's entries are empty in the loader's directory and nothing
        // maps through them before this write: the processor walks only the window's entries.
        unsafe { slot.write_volatile(Pte::kernel_rw(mapped.table(index)).raw()) };
    }
    FRAME_DATABASE_TABLES.set(mapped);
    tlb::flush_entire(Reach::ThisProcessor);
}

/// Run `fill` on the boot table at `frame_phys`, through the kernel image window, while it is
/// built.
///
/// # Panics
///
/// The frame is not page-aligned or lies outside the kernel image window.
#[cfg(target_arch = "x86")]
fn fill_new_table(frame_phys: PhysAddr, fill: impl FnOnce(&mut [EntryWord; PT_ENTRIES])) {
    assert!(
        frame_phys.is_page_aligned() && frame_phys.pfn() < IMAGE_WINDOW_FRAMES,
        "a boot table outside the kernel image window"
    );
    // SAFETY: the frame lies in the kernel image window (checked above), which maps physical
    // `[0, 16 MiB)` at `KERNEL_BASE + phys` from the boot loader on; page-aligned, so aligned for
    // words. Its caller (`install_boot_directory`, `map_frame_database`) just took it for the
    // table, out of the free lists or out of the boot's memory plan, so no other owner holds it,
    // and no directory names it yet, so the processor does not walk it: the reference, which
    // `fill` cannot keep, is the only access to it.
    fill(unsafe { &mut *((KERNEL_BASE + frame_phys.get()) as *mut [EntryWord; PT_ENTRIES]) });
}

/// Remove the boot directory's low identity window (called once the Multiboot info is consumed),
/// through the self-map: clears entries `[0, BOOT_TABLE_COUNT)` and flushes the TLB via a CR3
/// reload. User space is unmapped from here on.
///
/// # Panics
///
/// The boot directory is not the current one ([`install_boot_directory`] has not run), its kernel
/// window does not point at its identity tables, or the low window is gone already.
#[cfg(target_arch = "x86")]
pub fn teardown_low_identity() {
    let tables = boot_directory();
    assert_eq!(
        current_directory_phys(),
        tables.directory,
        "the low identity window torn down outside the boot directory"
    );
    // The kernel window must be established before the low window goes away.
    let image = layout::KERNEL_IMAGE.first_entry();
    for (i, &table) in tables.identity.iter().enumerate() {
        assert_eq!(
            self_map::pde(image + i).frame(),
            table,
            "kernel window is not mapped"
        );
    }
    assert!(
        self_map::pde(0).present(),
        "low identity window is already gone"
    );
    remove_low_identity();
}

/// Install the scratch table in the boot directory, once, right after [`teardown_low_identity`],
/// through the self-map the directory carries from its construction ([`BootTables`]); the table
/// was zeroed there too. No TLB flush needed: the window was not mapped before.
///
/// # Panics
///
/// The boot directory's self-map is not in place, or the scratch table is installed already.
#[cfg(target_arch = "x86")]
pub fn init_table_access() {
    let tables = boot_directory();
    // The frame only: the processor sets accessed and dirty bits in the entry as it walks it.
    let self_entry = self_map::pde(SELF_MAP_SLOT);
    assert!(
        self_entry.present() && self_entry.frame() == tables.directory,
        "the boot directory's self-map is not in place"
    );
    assert!(
        !self_map::pde(SCRATCH_SLOT).present(),
        "scratch table already installed"
    );
    self_map::set_pde(SCRATCH_SLOT, Pte::kernel_rw(tables.scratch));
}

/// The shared scratch table's physical address (one of the boot's tables, never released).
#[cfg(target_arch = "x86")]
pub fn scratch_table_phys() -> PhysAddr {
    boot_directory().scratch
}

/// The boot directory's physical address: the address space the kernel returns to between
/// processes.
#[cfg(target_arch = "x86")]
pub fn boot_directory_phys() -> PhysAddr {
    boot_directory().directory
}

/// Re-install the low identity window (physical `[0, 16 MiB)` at its own addresses) in the current
/// directory, pointing its first entries at the boot directory's identity tables again: the
/// real-mode trampoline runs with paging off, where addresses are physical. Removed by
/// [`remove_low_identity`] before ring 3 runs again. The boot's own install lives in the boot
/// directory's construction ([`BootTables::fill_directory`]); this is the runtime form.
#[cfg(target_arch = "x86")]
pub fn install_low_identity() {
    for (i, &table) in boot_directory().identity.iter().enumerate() {
        self_map::set_pde(i, Pte::kernel_rw(table));
    }
    tlb::flush_entire(Reach::ThisProcessor);
}

/// Remove the low identity window from the current directory (the trampoline's
/// [`install_low_identity`]): entries `[0, BOOT_TABLE_COUNT)` cleared, TLB flushed.
#[cfg(target_arch = "x86")]
pub fn remove_low_identity() {
    for entry in 0..BOOT_TABLE_COUNT {
        self_map::set_pde(entry, Pte::EMPTY);
    }
    tlb::flush_entire(Reach::AllProcessors);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boot's frames come from below the window's end, the highest free one first, and leave
    /// the free lists; none when the window holds no free frame.
    #[test]
    fn window_frames_are_the_highest_free_ones_below_the_limit() {
        use crate::mem::frame::{
            ColorTables,
            FrameEntry,
            FrameState,
            NoHooks,
            DEFAULT_COLOR_COUNT,
        };
        let table: &'static mut [FrameEntry] =
            Box::leak(vec![FrameEntry::new(); 0x2000].into_boxed_slice());
        let buckets: &'static mut ColorTables = Box::leak(Box::new(ColorTables::new()));
        let mut db = FrameDb::new(table, buckets, DEFAULT_COLOR_COUNT, NoHooks);
        for frame in [5, 9, 0xFFE, 0x1000, 0x1800] {
            db.release(Pfn::new(frame), FrameState::Free);
        }
        let available = db.available();

        assert_eq!(
            take_window_frame(&mut db, Pfn::new(0x1000)),
            Some(Pfn::new(0xFFE).addr())
        );
        assert_eq!(db.entry(Pfn::new(0xFFE)).state, FrameState::Active);
        assert_eq!(
            take_window_frame(&mut db, Pfn::new(0x1000)),
            Some(Pfn::new(9).addr())
        );
        assert_eq!(
            take_window_frame(&mut db, Pfn::new(0x1000)),
            Some(Pfn::new(5).addr())
        );
        assert_eq!(take_window_frame(&mut db, Pfn::new(0x1000)), None);
        assert_eq!(db.available(), available - 3);
        // The frames past the window stay free.
        assert_eq!(db.entry(Pfn::new(0x1000)).state, FrameState::Free);
        assert_eq!(db.entry(Pfn::new(0x1800)).state, FrameState::Free);
        assert_eq!(db.audit(), Ok(()));
    }

    /// The image window's frame count is its 16 MiB.
    #[test]
    fn the_image_window_holds_4096_frames() {
        assert_eq!(IMAGE_WINDOW_FRAMES, Pfn::new(4096));
    }
}
