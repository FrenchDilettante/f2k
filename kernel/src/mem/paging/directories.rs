//! The directories' contents, pure over their entries: the boot directory and its tables as the
//! boot builds them, the frame database's tables, and a process directory assembled over the boot
//! directory's kernel half.

use super::{KERNEL_HALF_START, PT_ENTRIES, SCRATCH_SLOT, SELF_MAP_SLOT};
use crate::mem::layout;
use crate::mem::phys::{Pfn, PhysAddr};
use crate::mem::pte::{EntryWord, Pte};

/// The identity entry for page `page`: present, writable, mapping physical page `page`.
const fn identity_entry(page: usize) -> EntryWord {
    Pte::kernel_rw(Pfn::new(page as u32).addr()).raw()
}

/// Fill `table` with the identity mapping of the 1024 pages from `first_page`: page `first_page +
/// i` to physical page `first_page + i`.
fn fill_identity_table(table: &mut [EntryWord; PT_ENTRIES], first_page: usize) {
    for (i, entry) in table.iter_mut().enumerate() {
        *entry = identity_entry(first_page + i);
    }
}

/// How many boot page tables there are: one per directory entry of the kernel image window, each
/// mapping 4 MiB of physical `[0, 16 MiB)`.
pub const BOOT_TABLE_COUNT: usize = layout::KERNEL_IMAGE.entries;

/// The boot directory and the tables it owns, each in a frame of its own taken from the frame
/// database, by physical address: the directory the kernel runs in between processes, and whose
/// kernel half every process directory inherits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootTables {
    /// The directory.
    pub directory: PhysAddr,
    /// The identity tables over physical `[0, 16 MiB)`, 4 MiB apiece: the kernel image window's,
    /// and the low identity window's while it lasts.
    pub identity: [PhysAddr; BOOT_TABLE_COUNT],
    /// The scratch window's table ([`SCRATCH_SLOT`]), shared by every directory.
    pub scratch: PhysAddr,
    /// The frame database region's tables ([`map_frame_database`]), made before the directory.
    pub database: DatabaseTables,
}

/// The page tables mapping the frame database ([`layout::FRAME_DATABASE`]) from its start: `count`
/// tables in consecutive frames from physical `first`. None (`count` 0) until the boot maps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct DatabaseTables {
    /// The first table's physical address.
    pub first: PhysAddr,
    /// How many tables, one per directory entry of the region from its first.
    pub count: u32,
}

impl DatabaseTables {
    /// Table `index`'s physical address.
    pub const fn table(self, index: u32) -> PhysAddr {
        self.first.pfn().plus(index).addr()
    }

    /// Fill `table` (table `index`'s frame): its entries map the database's storage `storage`
    /// (frame numbers, consecutive) in order, from the region's start, kernel-only and writable;
    /// the entries past the storage's end map nothing.
    pub fn fill_table(
        index: u32,
        storage: core::ops::Range<Pfn>,
        table: &mut [EntryWord; PT_ENTRIES],
    ) {
        let first = storage.start + index * PT_ENTRIES as u32;
        for (i, entry) in table.iter_mut().enumerate() {
            let frame = first + i as u32;
            *entry = if frame < storage.end {
                Pte::kernel_rw(frame.addr()).raw()
            } else {
                Pte::EMPTY.raw()
            };
        }
    }

    /// Point `directory`'s entries for the region's first `count` windows at the tables.
    fn install(self, directory: &mut [EntryWord; PT_ENTRIES]) {
        for index in 0..self.count {
            directory[layout::FRAME_DATABASE.first_entry() + index as usize] =
                Pte::kernel_rw(self.table(index)).raw();
        }
    }
}

impl BootTables {
    /// The frames for the directory and its tables, from `allocate` (each call one page-aligned
    /// physical address): the directory first, then the identity tables in order, then the
    /// scratch table.
    pub fn allocate(mut allocate: impl FnMut() -> PhysAddr) -> BootTables {
        let directory = allocate();
        let mut identity = [PhysAddr::ZERO; BOOT_TABLE_COUNT];
        for table in &mut identity {
            *table = allocate();
        }
        let scratch = allocate();
        BootTables {
            directory,
            identity,
            scratch,
            database: DatabaseTables::default(),
        }
    }

    /// Fill `directory` (the directory's frame) as the boot loader fills its own, the self-map
    /// added: the low identity window's entries and the kernel image window's point at the identity
    /// tables, in order, the frame database's at its tables (the loader's directory carries them
    /// too: [`map_frame_database`]), and the self-map entry ([`SELF_MAP_SLOT`]) at the directory
    /// itself, so the directory is reached through the self-map from its first load on, like every
    /// other. Every other entry is empty, the scratch window's included ([`init_table_access`]
    /// installs it).
    pub fn fill_directory(&self, directory: &mut [EntryWord; PT_ENTRIES]) {
        directory.fill(0);
        let image = layout::KERNEL_IMAGE.first_entry();
        for (i, &table) in self.identity.iter().enumerate() {
            directory[i] = Pte::kernel_rw(table).raw();
            directory[image + i] = Pte::kernel_rw(table).raw();
        }
        directory[SELF_MAP_SLOT] = Pte::kernel_rw(self.directory).raw();
        self.database.install(directory);
    }

    /// Fill `table` (identity table `index`'s frame): pages `[index * 1024, (index + 1) * 1024)`
    /// mapped to themselves, as the boot loader's table `index` maps them.
    pub fn fill_identity(index: usize, table: &mut [EntryWord; PT_ENTRIES]) {
        fill_identity_table(table, index * PT_ENTRIES);
    }
}

/// Assemble a fresh process directory in `dir`: user half zeroed, kernel half inherited through
/// `read_base_entry` (called for each entry in `[KERNEL_HALF_START, PT_ENTRIES)` of the base
/// directory, which is only ever read), self-map entry pointing at the new directory's own frame
/// `own_phys`, scratch entry at the shared scratch table `scratch_phys`. The kernel stack region's
/// entries are inherited like the rest: its tables are shared, so every thread's gate stack is
/// mapped in the new directory as in every other.
///
/// Pure over the entries: the caller supplies how base entries are read (a volatile self-map read
/// on target, a plain array read in tests).
pub fn assemble_process_directory(
    dir: &mut [EntryWord; PT_ENTRIES],
    own_phys: PhysAddr,
    scratch_phys: PhysAddr,
    mut read_base_entry: impl FnMut(usize) -> EntryWord,
) {
    for entry in dir.iter_mut() {
        *entry = 0;
    }
    for (i, entry) in dir.iter_mut().enumerate().skip(KERNEL_HALF_START) {
        *entry = read_base_entry(i);
    }
    // The base's own links in the list of live directories are its own: the new directory's are
    // written when it is linked.
    dir[crate::mem::ktables::LINK_ENTRIES].fill(0);
    // Present and writable, and nothing else: no user bit (the self-map and scratch windows are
    // kernel-only) and no global bit (every entry must drop out of the TLB when CR3 reloads).
    dir[SELF_MAP_SLOT] = Pte::kernel_rw(own_phys).raw();
    dir[SCRATCH_SLOT] = Pte::kernel_rw(scratch_phys).raw();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::paging::{
        directory_index,
        gate_slot_base,
        gate_slot_top,
        GATE_SLOT_CAPACITY,
        PAGE_SIZE,
    };
    use crate::mem::phys::frame_run;
    use crate::mem::pte::{
        FRAME_MASK,
        PRESENT as PAGE_PRESENT,
        USER as PAGE_USER,
        WRITE as PAGE_WRITE,
    };

    /// Identity table `index` as the boot builds it, over a frame holding garbage.
    fn identity(index: usize) -> Box<[EntryWord; PT_ENTRIES]> {
        let mut table = Box::new([0xDEAD_BEEF; PT_ENTRIES]);
        BootTables::fill_identity(index, &mut table);
        table
    }

    /// One boot table per entry of the kernel image window: four, 16 MiB.
    #[test]
    fn the_boot_tables_cover_the_image_window() {
        assert_eq!(BOOT_TABLE_COUNT, 4);
        assert_eq!(
            (BOOT_TABLE_COUNT * PT_ENTRIES) as u32 * PAGE_SIZE,
            layout::KERNEL_IMAGE.size()
        );
    }

    #[test]
    fn the_first_table_maps_the_low_4mib_identity() {
        let low = identity(0);
        assert_eq!(low[0], 0x0000_0000 | PAGE_PRESENT | PAGE_WRITE);
        assert_eq!(low[256], 0x0010_0000 | PAGE_PRESENT | PAGE_WRITE);
        assert_eq!(low[1023], 0x003F_F000 | PAGE_PRESENT | PAGE_WRITE);
    }

    #[test]
    fn the_later_tables_map_the_next_4mib_each() {
        assert_eq!(identity(1)[0], 0x0040_0000 | PAGE_PRESENT | PAGE_WRITE);
        assert_eq!(identity(1)[1023], 0x007F_F000 | PAGE_PRESENT | PAGE_WRITE);
        assert_eq!(identity(2)[0], 0x0080_0000 | PAGE_PRESENT | PAGE_WRITE);
        assert_eq!(identity(3)[1023], 0x00FF_F000 | PAGE_PRESENT | PAGE_WRITE);
    }

    #[test]
    fn every_entry_is_present_writable_and_in_window() {
        for t in 0..BOOT_TABLE_COUNT {
            for (i, &entry) in identity(t).iter().enumerate() {
                assert_eq!(entry & FRAME_MASK, ((t * PT_ENTRIES + i) * 4096) as u32);
                assert_eq!(entry & !FRAME_MASK, PAGE_PRESENT | PAGE_WRITE);
            }
        }
    }

    /// The boot tables from a frame-allocator stand-in handing out the frames `frames` names, in
    /// order.
    fn allocated(frames: &[u32]) -> BootTables {
        let mut next = frames.iter().copied();
        BootTables::allocate(|| PhysAddr::new(next.next().expect("the stand-in ran out of frames")))
    }

    /// The frames are taken in order: the directory, the identity tables, the scratch table.
    #[test]
    fn the_boot_tables_take_their_frames_in_order() {
        let tables = allocated(&[
            0x7F_0000, 0x7E_0000, 0x7D_0000, 0x10_5000, 0x20_0000, 0x3000,
        ]);
        assert_eq!(
            tables,
            BootTables {
                directory: PhysAddr::new(0x7F_0000),
                identity: [
                    PhysAddr::new(0x7E_0000),
                    PhysAddr::new(0x7D_0000),
                    PhysAddr::new(0x10_5000),
                    PhysAddr::new(0x20_0000)
                ],
                scratch: PhysAddr::new(0x3000),
                database: DatabaseTables::default(),
            }
        );
    }

    /// The frame database's tables map its storage in order from the region's start, kernel-only
    /// and writable, nothing past the storage's end; the boot directory carries them at the
    /// region's first entries, and a process directory inherits them.
    #[test]
    fn the_frame_database_tables_map_its_storage() {
        let storage = 0x3_0000..0x3_0000 + 1500;
        let mut table = Box::new([0xDEAD_BEEF; PT_ENTRIES]);
        DatabaseTables::fill_table(0, frame_run(storage.clone()), &mut table);
        assert_eq!(table[0], Pte::kernel_rw(PhysAddr::new(0x3000_0000)).raw());
        assert_eq!(
            table[1023],
            Pte::kernel_rw(PhysAddr::new((0x3_0000 + 1023) * PAGE_SIZE)).raw()
        );
        DatabaseTables::fill_table(1, frame_run(storage), &mut table);
        assert_eq!(
            table[0],
            Pte::kernel_rw(PhysAddr::new((0x3_0000 + 1024) * PAGE_SIZE)).raw()
        );
        assert_eq!(
            table[475],
            Pte::kernel_rw(PhysAddr::new((0x3_0000 + 1499) * PAGE_SIZE)).raw()
        );
        assert!(table[476..].iter().all(|&entry| entry == 0));

        let mut tables = allocated(&[
            0xFF_F000, 0xFF_E000, 0xFF_D000, 0xFF_C000, 0xFF_B000, 0xFF_A000,
        ]);
        tables.database = DatabaseTables {
            first: PhysAddr::new(0xF0_0000),
            count: 2,
        };
        let mut directory = Box::new([0 as EntryWord; PT_ENTRIES]);
        tables.fill_directory(&mut directory);
        let first = layout::FRAME_DATABASE.first_entry();
        assert_eq!(
            directory[first],
            Pte::kernel_rw(PhysAddr::new(0xF0_0000)).raw()
        );
        assert_eq!(
            directory[first + 1],
            Pte::kernel_rw(PhysAddr::new(0xF0_1000)).raw()
        );
        assert_eq!(directory[first + 2], 0);
        let process = assembled(&directory, 0x60_0000, tables.scratch.get());
        assert_eq!(process[first..first + 2], directory[first..first + 2]);
    }

    /// The built directory holds exactly the boot loader's picture plus the self-map: the low
    /// identity window's entries and the kernel image window's at the allocated identity
    /// tables, in order, the self-map entry at the directory's own frame, and nothing else
    /// (whatever the frame held before).
    #[test]
    fn the_boot_directory_names_its_own_tables_and_nothing_else() {
        let tables = allocated(&[
            0xFF_F000, 0xFF_E000, 0xFF_D000, 0xFF_C000, 0xFF_B000, 0xFF_A000,
        ]);
        let mut directory = Box::new([0xDEAD_BEEF; PT_ENTRIES]);
        tables.fill_directory(&mut directory);

        let image = layout::KERNEL_IMAGE.first_entry();
        assert_eq!(image, 512);
        let mut expected = [0 as EntryWord; PT_ENTRIES];
        for (i, table) in [0xFF_E000, 0xFF_D000, 0xFF_C000, 0xFF_B000]
            .into_iter()
            .enumerate()
        {
            expected[i] = table | PAGE_PRESENT | PAGE_WRITE;
            expected[image + i] = table | PAGE_PRESENT | PAGE_WRITE;
        }
        expected[SELF_MAP_SLOT] = 0xFF_F000 | PAGE_PRESENT | PAGE_WRITE;
        assert_eq!(*directory, expected);
        // The scratch table is installed later, by the table access's own step.
        assert_eq!(directory[SCRATCH_SLOT], 0);
        // No user bit anywhere: the low window is the kernel's until its teardown.
        assert!(directory.iter().all(|&entry| entry & PAGE_USER == 0));
    }

    /// A process directory built over the boot directory inherits its kernel window, with the
    /// identity tables the boot allocated.
    #[test]
    fn process_directories_inherit_the_boot_directorys_kernel_window() {
        let tables = allocated(&[
            0x50_0000, 0x51_0000, 0x52_0000, 0x53_0000, 0x54_0000, 0x55_0000,
        ]);
        let mut boot = Box::new([0 as EntryWord; PT_ENTRIES]);
        tables.fill_directory(&mut boot);
        let process = assembled(&boot, 0x60_0000, tables.scratch.get());
        let image = layout::KERNEL_IMAGE.first_entry();
        for (i, &table) in tables.identity.iter().enumerate() {
            assert_eq!(Pte::from_raw(process[image + i]).frame(), table);
            assert_eq!(process[i], 0, "the low window is not inherited");
        }
        assert_eq!(
            process[SELF_MAP_SLOT],
            Pte::kernel_rw(PhysAddr::new(0x60_0000)).raw()
        );
        assert_eq!(
            process[SCRATCH_SLOT],
            Pte::kernel_rw(PhysAddr::new(0x55_0000)).raw()
        );
    }

    /// Assemble a directory from `base` into a buffer pre-filled with garbage: creation must not
    /// depend on the target frame's prior contents.
    fn assembled(
        base: &[EntryWord; PT_ENTRIES],
        own: u32,
        scratch: u32,
    ) -> [EntryWord; PT_ENTRIES] {
        let mut dir = [0xDEAD_BEEF; PT_ENTRIES];
        let (own, scratch) = (PhysAddr::new(own), PhysAddr::new(scratch));
        assemble_process_directory(&mut dir, own, scratch, |i| base[i]);
        dir
    }

    /// The kernel half is inherited wholesale except the two runtime slots, the kernel stack
    /// region's shared tables included; the user half starts zero no matter what the target frame
    /// held before.
    #[test]
    fn process_directory_inherits_the_kernel_half_and_zeroes_the_user_half() {
        let stacks = layout::KERNEL_STACKS;
        let mut base = [0 as EntryWord; PT_ENTRIES];
        base[512] = 0x0010_1000 | PAGE_PRESENT | PAGE_WRITE;
        base[513] = 0x0050_1000 | PAGE_PRESENT | PAGE_WRITE;
        base[700] = 0x0090_0000 | PAGE_PRESENT | PAGE_WRITE | PAGE_USER;
        for (i, entry) in (stacks.first_entry()..stacks.end_entry()).enumerate() {
            base[entry] = (0x00C0_0000 + i as u32 * PAGE_SIZE) | PAGE_PRESENT | PAGE_WRITE;
        }
        base[1023] = 0x00B0_0000 | PAGE_PRESENT | PAGE_WRITE;
        let dir = assembled(&base, 0x9000, 0xB000);

        for i in 0..PT_ENTRIES {
            if i == SELF_MAP_SLOT || i == SCRATCH_SLOT {
                continue;
            }
            let expected = if i < KERNEL_HALF_START { 0 } else { base[i] };
            assert_eq!(dir[i], expected, "entry {i}");
        }
    }

    /// The self-map entry points at the directory's own frame; the scratch entry at the shared
    /// scratch table. Both carry exactly present+writable: no user bit (kernel-only windows) and no
    /// global bit (every entry must leave the TLB on a CR3 reload).
    #[test]
    fn runtime_slots_point_at_the_directory_and_the_shared_scratch_table() {
        let dir = assembled(&[0; PT_ENTRIES], 0x0090_0000, 0x00B0_0000);
        assert_eq!(dir[SELF_MAP_SLOT], 0x0090_0000 | PAGE_PRESENT | PAGE_WRITE);
        assert_eq!(dir[SCRATCH_SLOT], 0x00B0_0000 | PAGE_PRESENT | PAGE_WRITE);
    }

    /// Two directories from the same base share the kernel half (the same user VAs resolve through
    /// different tables) but each self-map points at its own directory. This is the layout root of
    /// two processes linking at the same image base.
    #[test]
    fn sibling_directories_share_the_kernel_half_but_not_their_self_maps() {
        let mut base = [0 as EntryWord; PT_ENTRIES];
        base[512] = 0x0010_1000 | PAGE_PRESENT | PAGE_WRITE;
        base[513] = 0x0050_1000 | PAGE_PRESENT | PAGE_WRITE;
        let first = assembled(&base, 0x0090_0000, 0x00B0_0000);
        let second = assembled(&base, 0x0095_0000, 0x00B0_0000);

        for i in KERNEL_HALF_START..PT_ENTRIES {
            if i == SELF_MAP_SLOT {
                assert_eq!(first[i] & FRAME_MASK, 0x0090_0000);
                assert_eq!(second[i] & FRAME_MASK, 0x0095_0000);
            } else {
                assert_eq!(first[i], second[i], "entry {i}");
            }
        }
        for i in 0..KERNEL_HALF_START {
            assert_eq!(first[i], 0);
            assert_eq!(second[i], 0);
        }
    }

    /// The kernel stack region's tables, present in the base (the master, which every table made on
    /// demand reaches), are every directory's: two directories assembled from it name the same
    /// tables, so a stack mapped for a thread of one is mapped in the other, a slot straddling two
    /// tables included.
    #[test]
    fn every_directory_inherits_the_kernel_stack_tables() {
        let stacks = layout::KERNEL_STACKS;
        let mut base = [0 as EntryWord; PT_ENTRIES];
        base[512] = 0x0010_1000 | PAGE_PRESENT | PAGE_WRITE;
        let tables: Vec<u32> = (0..stacks.entries as u32)
            .map(|i| 0x00C0_0000 + i * PAGE_SIZE)
            .collect();
        for (entry, table) in (stacks.first_entry()..stacks.end_entry()).zip(&tables) {
            base[entry] = table | PAGE_PRESENT | PAGE_WRITE;
        }
        let first = assembled(&base, 0x0090_0000, 0x00B0_0000);
        let second = assembled(&base, 0x0095_0000, 0x00B0_0000);

        for (entry, table) in (stacks.first_entry()..stacks.end_entry()).zip(&tables) {
            for dir in [&first, &second] {
                assert_eq!(
                    dir[entry],
                    table | PAGE_PRESENT | PAGE_WRITE,
                    "entry {entry}"
                );
            }
        }
        let straddling = (0..GATE_SLOT_CAPACITY as u32)
            .find(|&index| gate_slot_base(index) >> 22 != (gate_slot_top(index) - 1) >> 22)
            .expect("a slot straddles a table boundary");
        for vaddr in [gate_slot_base(straddling), gate_slot_top(straddling) - 1] {
            let window = directory_index(vaddr);
            assert!(stacks.holds_entry(window));
            assert_eq!(first[window], second[window]);
            assert_ne!(first[window] & PAGE_PRESENT, 0);
        }
    }
}
