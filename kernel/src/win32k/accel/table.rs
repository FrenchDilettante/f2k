//! The accelerator table pool: the tables' records and the registry holding them.

use core::ptr::NonNull;

use rtl::accel::Accel;

use super::super::class::Owner;
use super::super::handle::{Refusal, UserHandles, UserObject};
use super::Failure;
use crate::slots::{Id, KernelId, Record, Slots, KERNEL_PAGES, PAGE};

/// How many entries a table holds in its record; a longer one's are in a block of their own.
pub const INLINE: usize = 32;

/// An ACCEL's bytes.
const ACCEL_BYTES: usize = core::mem::size_of::<Accel>();

/// The table pool's kind of id.
pub enum TableTag {}

/// A table's id: its slot in the pool and the slot's uniqueness count.
pub type TableId = Id<TableTag>;

impl TableId {
    /// The id of the slot `index`, its first count (the handle table's tests).
    #[cfg(test)]
    pub const fn for_tests(index: u16) -> Self {
        Id::new(index, 1)
    }
}

/// Why an accelerator operation failed: the Win32 error code (winerror.h) the decision reports.
const TABLES_PER_CHUNK: usize = PAGE / (core::mem::size_of::<Table>() + 8);

// Measured: 228-byte tables on target, 17 to a page (the host's pointer is 8 bytes, its count
// not pinned).
#[cfg(target_arch = "x86")]
const _: () = assert!(TABLES_PER_CHUNK == 17);
const _: () = assert!(Slots::<Table, KernelId<TableTag>, TABLES_PER_CHUNK>::CHUNK_PAGES == 1);

/// `pages` zeroed pages for a table's entries, page-aligned: a block of the nonpaged pool, kept
/// until [`give`] (on the host, the allocator's); none when there is no room.
fn take(pages: usize) -> Option<NonNull<Accel>> {
    #[cfg(target_arch = "x86")]
    {
        let block = crate::mem::pool::allocate(pages * PAGE)?;
        let at = block.virtual_address();
        // The pool keeps the block's pages mapped until `give` releases them by their address.
        core::mem::forget(block);
        NonNull::new(at as usize as *mut Accel)
    }
    #[cfg(not(target_arch = "x86"))]
    {
        let layout = std::alloc::Layout::from_size_align(pages * PAGE, PAGE).ok()?;
        // SAFETY: the layout's size is not zero (a block holds more than `INLINE` entries).
        NonNull::new(unsafe { std::alloc::alloc_zeroed(layout) }.cast::<Accel>())
    }
}

/// Give back the `pages` pages at `at` that [`take`] handed out.
///
/// # Safety
///
/// `at` and `pages` are a [`take`]'s, given back once, and nothing refers to the memory after.
unsafe fn give(at: NonNull<Accel>, pages: usize) {
    #[cfg(target_arch = "x86")]
    {
        crate::mem::pool::release_block(at.as_ptr() as usize as u32, pages * PAGE);
    }
    #[cfg(not(target_arch = "x86"))]
    {
        let layout = std::alloc::Layout::from_size_align(pages * PAGE, PAGE).unwrap();
        // SAFETY: the caller's contract: `take`'s memory, of this layout.
        unsafe { std::alloc::dealloc(at.as_ptr().cast::<u8>(), layout) };
    }
}

/// The pages a block of `entries` entries takes; none when their bytes overflow.
fn pages_for(entries: usize) -> Option<usize> {
    Some(entries.checked_mul(ACCEL_BYTES)?.div_ceil(PAGE))
}

/// The resource a table was loaded from: its module and its data's address (0 for a table
/// CreateAcceleratorTable made).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub module: u32,
    pub resource: u32,
}

/// One table's record.
struct Table {
    handle: u32,
    owner: Owner,
    source: Source,
    /// How many loads of its resource it answers for (1 for a created table).
    loads: u32,
    /// How many entries it holds, and how many it was made for.
    count: u32,
    capacity: u32,
    /// The block its entries are in when it was made for more than [`INLINE`], and its pages (the
    /// table's own: given back when it is destroyed); none for a shorter table.
    block: Option<NonNull<Accel>>,
    pages: u32,
    /// A shorter table's entries.
    inline: [Accel; INLINE],
}

// SAFETY: the block is the table's alone (nothing else names its pages), so moving the table to
// another thread moves that ownership with it.
unsafe impl Send for Table {}

impl Table {
    const EMPTY: Self = Table {
        handle: 0,
        owner: 0,
        source: Source {
            module: 0,
            resource: 0,
        },
        loads: 0,
        count: 0,
        capacity: 0,
        block: None,
        pages: 0,
        inline: [Accel {
            virt: 0,
            pad: 0,
            key: 0,
            cmd: 0,
        }; INLINE],
    };

    /// The room for its entries: as many as it was made for.
    fn room(&mut self) -> &mut [Accel] {
        match self.block {
            // SAFETY: the block's pages hold `capacity` entries (`take`'s, sized for them in
            // `create`), mapped and the table's alone until it is destroyed; the exclusive borrow
            // of the table makes this the only reference to them.
            Some(at) => unsafe {
                core::slice::from_raw_parts_mut(at.as_ptr(), self.capacity as usize)
            },
            None => &mut self.inline[..self.capacity as usize],
        }
    }

    /// Its entries.
    fn entries(&self) -> &[Accel] {
        match self.block {
            // SAFETY: as in `room`: the first `count` (≤ `capacity`) of the block's entries,
            // written by `append`, and borrowed for as long as the table is.
            Some(at) => unsafe { core::slice::from_raw_parts(at.as_ptr(), self.count as usize) },
            None => &self.inline[..self.count as usize],
        }
    }
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for Table {
    unsafe fn write_fresh(at: *mut Self, _: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(Self::EMPTY) };
    }
}

/// The accelerator registry: the table pool. Its tables' handles are the user handle table's
/// ([`UserHandles`], the window registry's), which the calls that make, find or destroy a table
/// are lent.
pub struct Accelerators {
    tables: Slots<Table, KernelId<TableTag>, TABLES_PER_CHUNK>,
    /// The pages the longer tables' entries hold.
    pages: usize,
}

impl Accelerators {
    /// An empty registry: no table, no chunk made.
    pub const fn new() -> Self {
        Accelerators {
            tables: Slots::new(),
            pages: 0,
        }
    }

    /// Write an empty registry at `at`.
    pub fn write_empty(at: super::super::place::Place<'_, Accelerators>) {
        at.write(Self::new());
    }

    /// The table `handle` names in `handles`, when it is live; ERROR_INVALID_ACCEL_HANDLE
    /// otherwise (another kind's handle among them).
    pub fn table_of(&self, handles: &UserHandles, handle: u32) -> Result<TableId, Failure> {
        handles
            .accelerator_table(handle)
            .filter(|&id| self.tables.get(id).is_some())
            .ok_or(Failure::InvalidAccelHandle)
    }

    /// The table the process `owner` loaded from `source` and has not destroyed as often as it
    /// loaded it, its load count up: LoadAccelerators's answer for a resource it loaded before.
    /// The resource data's address names the resource, whatever handle named its module (NULL
    /// or the module's own).
    pub fn load_again(&mut self, owner: Owner, source: Source) -> Option<u32> {
        if source.resource == 0 {
            return None;
        }
        let (_, table) = self
            .tables
            .iter_mut()
            .find(|(_, t)| t.owner == owner && t.source.resource == source.resource)?;
        table.loads += 1;
        Some(table.handle)
    }

    /// A new, empty table of the process `owner` for `capacity` entries, loaded from `source`
    /// (none: made); its handle. ERROR_INVALID_PARAMETER for no entries, ERROR_NOT_ENOUGH_MEMORY
    /// when the pool has no room for the table or its entries, ERROR_NO_MORE_USER_HANDLES when the
    /// process holds its quota's worth of USER objects or the handle table is at its ceiling.
    pub fn create(
        &mut self,
        handles: &mut UserHandles,
        owner: Owner,
        source: Source,
        capacity: u32,
    ) -> Result<u32, Failure> {
        if capacity == 0 {
            return Err(Failure::InvalidParameter);
        }
        let mut block = None;
        let mut pages = 0;
        if capacity as usize > INLINE {
            pages = pages_for(capacity as usize).ok_or(Failure::NotEnoughMemory)?;
            block = Some(take(pages).ok_or(Failure::NotEnoughMemory)?);
        }
        let (id, table) = match self.tables.allocate_or_grow(0, &KERNEL_PAGES) {
            Ok(taken) => taken,
            Err(_) => {
                if let Some(at) = block {
                    // SAFETY: just taken, for `pages` pages, and named nowhere else.
                    unsafe { give(at, pages) };
                }
                return Err(Failure::NotEnoughMemory);
            }
        };
        let handle = match handles.insert(Some(owner), UserObject::AcceleratorTable(id)) {
            Ok(handle) => handle,
            Err(refusal) => {
                if let Some(at) = block {
                    // SAFETY: just taken, for `pages` pages, and named nowhere else.
                    unsafe { give(at, pages) };
                }
                self.tables.free(id);
                return Err(match refusal {
                    Refusal::NoMoreUserHandles => Failure::NoMoreUserHandles,
                    Refusal::NoMemory => Failure::NotEnoughMemory,
                });
            }
        };
        // Field by field: a whole record would cross the gate stack as a temporary. The entries
        // past the count are never read.
        table.handle = handle;
        table.owner = owner;
        table.source = source;
        table.loads = 1;
        table.count = 0;
        table.capacity = capacity;
        table.block = block;
        table.pages = pages as u32;
        self.pages += pages;
        Ok(handle)
    }

    /// Append `entries` to the table `id`, as they stand (a last-entry flag in an entry's fVirt
    /// is kept: the translation stops at it, the copy drops it);
    /// ERROR_INVALID_PARAMETER when they are more than it was made for,
    /// ERROR_INVALID_ACCEL_HANDLE when `id` names no live table.
    pub fn append(&mut self, id: TableId, entries: &[Accel]) -> Result<(), Failure> {
        let table = self.tables.get_mut(id).ok_or(Failure::InvalidAccelHandle)?;
        let count = table.count as usize;
        let end = count + entries.len();
        if end > table.capacity as usize {
            return Err(Failure::InvalidParameter);
        }
        for (slot, entry) in table.room()[count..end].iter_mut().zip(entries) {
            *slot = Accel { pad: 0, ..*entry };
        }
        table.count = end as u32;
        Ok(())
    }

    /// The table's entries (none when `id` names no live table).
    pub fn entries(&self, id: TableId) -> &[Accel] {
        self.tables.get(id).map_or(&[], Table::entries)
    }

    /// DestroyAcceleratorTable: the table's load count down, the table destroyed with its last
    /// load; whether it was destroyed (false too when `id` names no live table).
    pub fn destroy(&mut self, handles: &mut UserHandles, id: TableId) -> bool {
        let Some(table) = self.tables.get_mut(id) else {
            return false;
        };
        if table.loads > 1 {
            table.loads -= 1;
            return false;
        }
        handles.close(table.handle);
        if let Some(at) = table.block.take() {
            let pages = core::mem::take(&mut table.pages) as usize;
            // SAFETY: the table's block, of `pages` pages, taken by `create`; the record no longer
            // names it (and the table goes now), so nothing refers to it.
            unsafe { give(at, pages) };
            self.pages -= pages;
        }
        table.count = 0;
        table.capacity = 0;
        self.tables.free(id)
    }

    /// Destroy every table of the process `owner`, at its end, whatever its load count.
    pub fn destroy_owner(&mut self, handles: &mut UserHandles, owner: Owner) {
        let mut from = 0;
        loop {
            let next = self
                .tables
                .iter_mut()
                .find(|(id, table)| id.index >= from && table.owner == owner);
            let Some((id, table)) = next else {
                break;
            };
            table.loads = 1;
            self.destroy(handles, id);
            from = id.index;
        }
    }

    /// How many tables are live.
    pub fn live(&self) -> usize {
        self.tables.live() as usize
    }

    /// How many pages the longer tables' entries hold (none once every table is gone).
    pub fn entry_pages(&self) -> usize {
        self.pages
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;

    use rtl::accel::Modifiers;
    use rtl::user::WM_KEYDOWN;

    use super::super::walked;
    use super::*;
    use crate::slots::Id;

    const OWNER: Owner = 3;

    /// The accelerator registry and the handle table its tables' handles are in.
    struct Fixture {
        accels: Box<Accelerators>,
        handles: Box<UserHandles>,
    }

    impl Fixture {
        /// A table for 3 entries.
        fn create(&mut self, owner: Owner, source: Source) -> Result<u32, Failure> {
            self.create_for(owner, source, 3)
        }

        fn create_for(
            &mut self,
            owner: Owner,
            source: Source,
            capacity: u32,
        ) -> Result<u32, Failure> {
            self.accels
                .create(&mut self.handles, owner, source, capacity)
        }

        fn table_of(&self, handle: u32) -> Result<TableId, Failure> {
            self.accels.table_of(&self.handles, handle)
        }

        fn destroy(&mut self, id: TableId) -> bool {
            self.accels.destroy(&mut self.handles, id)
        }

        fn destroy_owner(&mut self, owner: Owner) {
            self.accels.destroy_owner(&mut self.handles, owner);
        }
    }

    impl core::ops::Deref for Fixture {
        type Target = Accelerators;

        fn deref(&self) -> &Accelerators {
            &self.accels
        }
    }

    impl core::ops::DerefMut for Fixture {
        fn deref_mut(&mut self) -> &mut Accelerators {
            &mut self.accels
        }
    }

    fn accelerators() -> Fixture {
        let mut boxed = Box::<Accelerators>::new_uninit();
        let mut handles = Box::<UserHandles>::new_uninit();
        // SAFETY: the boxes' memory, valid and aligned, written whole before it is assumed.
        unsafe {
            Accelerators::write_empty(boxed.as_mut().into());
            UserHandles::write_empty(handles.as_mut().into());
            Fixture {
                accels: boxed.assume_init(),
                handles: handles.assume_init(),
            }
        }
    }

    /// A resource's table answers every load until it is destroyed as often; a made one goes at
    /// once, and the process's end takes what is left.
    #[test]
    fn loads_share_a_table_until_destroyed_as_often() {
        let mut a = accelerators();
        let source = Source {
            module: 0x40_0000,
            resource: 0x40_A000,
        };
        assert_eq!(a.load_again(OWNER, source), None);
        let table = a.create(OWNER, source).unwrap();
        let id = a.table_of(table).unwrap();
        let f5 = Accel {
            virt: 0x81,
            pad: 0,
            key: 116,
            cmd: 303,
        };
        a.append(id, &[f5]).unwrap();
        assert_eq!(
            a.entries(id)[0].virt,
            0x81,
            "the last-entry flag is kept, for the translation's walk to stop at"
        );
        assert_eq!(a.load_again(OWNER, source), Some(table));
        assert_eq!(
            a.load_again(OWNER + 1, source),
            None,
            "another process's own"
        );
        assert!(!a.destroy(id));
        assert_eq!(a.table_of(table), Ok(id));
        assert!(a.destroy(id));
        assert_eq!(a.table_of(table), Err(Failure::InvalidAccelHandle));
        let made = a
            .create(
                OWNER,
                Source {
                    module: 0,
                    resource: 0,
                },
            )
            .unwrap();
        assert_eq!(
            a.load_again(
                OWNER,
                Source {
                    module: 0,
                    resource: 0
                }
            ),
            None
        );
        a.load_again(OWNER, source);
        a.create(OWNER, source).unwrap();
        a.load_again(OWNER, source);
        a.destroy_owner(OWNER);
        assert_eq!(a.live(), 0);
        assert_eq!(a.table_of(made), Err(Failure::InvalidAccelHandle));
        assert_eq!(
            a.table_of(0x7FFC),
            Err(Failure::InvalidAccelHandle),
            "a slot holding nothing"
        );
    }

    const MADE: Source = Source {
        module: 0,
        resource: 0,
    };

    /// `n` distinct entries: the last-entry flag set on each, the key and command numbered.
    fn numbered(n: usize) -> std::vec::Vec<Accel> {
        (0..n)
            .map(|i| Accel {
                virt: 0x81,
                pad: 7,
                key: i as u16,
                cmd: (i as u16).wrapping_mul(3),
            })
            .collect()
    }

    /// A table of any length holds what it was made for, appended a chunk at a time as the service
    /// does, and no more; its entries cut to the bits a table keeps, in order. The longer ones'
    /// entries take a block of pages sized to them, given back with the table.
    #[test]
    fn tables_hold_as_many_entries_as_they_are_made_for() {
        let mut a = accelerators();
        for n in [1, INLINE, INLINE + 1, 128, 129, 1000] {
            let table = a.create_for(OWNER, MADE, n as u32).unwrap();
            let id = a.table_of(table).unwrap();
            let entries = numbered(n);
            for chunk in entries.chunks(64) {
                a.append(id, chunk).unwrap();
            }
            assert_eq!(a.entries(id).len(), n);
            for (kept, given) in a.entries(id).iter().zip(&entries) {
                assert_eq!(*kept, Accel { pad: 0, ..*given }, "{n}: held as given");
            }
            assert_eq!(
                a.append(id, &entries[..1]),
                Err(Failure::InvalidParameter),
                "{n}: no more than it was made for"
            );
            assert_eq!(a.entries(id).len(), n);
            let pages = if n > INLINE {
                (n * ACCEL_BYTES).div_ceil(PAGE)
            } else {
                0
            };
            assert_eq!(a.entry_pages(), pages, "{n}");
            assert!(a.destroy(id));
            assert_eq!(a.entry_pages(), 0);
        }
        assert_eq!(a.live(), 0);
        assert_eq!(a.create_for(OWNER, MADE, 0), Err(Failure::InvalidParameter));
        assert_eq!(a.live(), 0);
    }

    /// A created entry is held with its fVirt as given, every bit (0x81, 0x41, 0xFF), and the
    /// translation's walk stops at the first carrying the last-entry flag.
    #[test]
    fn an_entry_is_held_as_given_and_the_walk_stops_at_the_last_flag() {
        let mut a = accelerators();
        let table = a.create_for(OWNER, MADE, 3).unwrap();
        let id = a.table_of(table).unwrap();
        let given = [
            Accel {
                virt: 0x81,
                pad: 7,
                key: 0x75, // VK_F6
                cmd: 421,
            },
            Accel {
                virt: 0x41,
                pad: 0,
                key: 118,
                cmd: 403,
            },
            Accel {
                virt: 0xFF,
                pad: 0,
                key: 0x76, // VK_F7
                cmd: 422,
            },
        ];
        a.append(id, &given).unwrap();
        let virts: std::vec::Vec<u8> = a.entries(id).iter().map(|entry| entry.virt).collect();
        assert_eq!(virts, [0x81, 0x41, 0xFF]);
        assert_eq!(walked(a.entries(id)).len(), 1, "the walk stops at the flag");
        assert_eq!(
            rtl::accel::find(
                walked(a.entries(id)),
                WM_KEYDOWN,
                0x76,
                Modifiers::default()
            ),
            None,
            "F7 is past the flag"
        );
        assert!(a.destroy(id));
        // No flag: the walk covers every entry.
        let table = a.create_for(OWNER, MADE, 2).unwrap();
        let id = a.table_of(table).unwrap();
        a.append(id, &given[1..]).unwrap();
        assert_eq!(walked(a.entries(id)).len(), 2);
        assert!(a.destroy(id));
    }

    /// TranslateAccelerator's match finds an entry past the old 128 cap.
    #[test]
    fn a_long_tables_last_entry_matches() {
        let mut a = accelerators();
        let table = a.create_for(OWNER, MADE, 1000).unwrap();
        let id = a.table_of(table).unwrap();
        let mut entries = std::vec![Accel::default(); 1000];
        entries[999] = Accel {
            virt: 0x01, // FVIRTKEY
            pad: 0,
            key: 0x74, // VK_F5
            cmd: 4242,
        };
        a.append(id, &entries).unwrap();
        let found = rtl::accel::find(a.entries(id), WM_KEYDOWN, 0x74, Modifiers::default());
        assert_eq!(found.map(|entry| entry.cmd), Some(4242));
    }

    /// A long table destroyed, its slot and pages are taken again by the next: the old id names
    /// nothing, the new table's entries are its own.
    #[test]
    fn a_long_tables_slot_and_pages_are_reused() {
        let mut a = accelerators();
        let first = a.create_for(OWNER, MADE, 1000).unwrap();
        let id = a.table_of(first).unwrap();
        a.append(id, &numbered(1000)).unwrap();
        assert!(a.destroy(id));
        assert_eq!(a.entry_pages(), 0);

        let second = a.create_for(OWNER, MADE, 129).unwrap();
        let again = a.table_of(second).unwrap();
        assert_eq!(again.index, id.index);
        assert_eq!(a.entries(id), &[]);
        assert_eq!(a.entries(again), &[], "a fresh table holds no entry");
        let entries: std::vec::Vec<Accel> = numbered(129)
            .into_iter()
            .map(|e| Accel { virt: 0x03, ..e })
            .collect();
        a.append(again, &entries).unwrap();
        assert!(a
            .entries(again)
            .iter()
            .all(|e| e.virt == 0x03 && e.pad == 0));
        assert_eq!(a.entry_pages(), 1);

        // A short table in the same slot holds its entries in the record again.
        assert!(a.destroy(again));
        let third = a.create_for(OWNER, MADE, 1).unwrap();
        let short = a.table_of(third).unwrap();
        a.append(short, &numbered(1)).unwrap();
        assert_eq!(a.entries(short).len(), 1);
        assert_eq!(a.entry_pages(), 0);
        assert!(a.destroy(short));
    }

    /// The process's end gives back every table's pages, whatever its load count; another
    /// process's stay.
    #[test]
    fn the_process_end_gives_back_its_tables_pages() {
        let mut a = accelerators();
        let mut longest = 0;
        for (i, n) in [1u32, 128, 129, 1000, 5000].into_iter().enumerate() {
            let source = Source {
                module: 0x40_0000,
                resource: 0x40_A000 + 16 * i as u32,
            };
            let table = a.create_for(OWNER, source, n).unwrap();
            let id = a.table_of(table).unwrap();
            a.append(id, &numbered(n as usize)).unwrap();
            a.load_again(OWNER, source);
            longest = n;
        }
        let other = a.create_for(OWNER + 1, MADE, 129).unwrap();
        let other_id = a.table_of(other).unwrap();
        assert_eq!(longest, 5000);
        assert_eq!(a.entry_pages(), 1 + 1 + 2 + 8 + 1);
        a.destroy_owner(OWNER);
        assert_eq!(a.live(), 1);
        assert_eq!(a.entry_pages(), 1, "the other process's table's");
        assert_eq!(a.entries(other_id).len(), 0);
        a.destroy_owner(OWNER + 1);
        assert_eq!(a.live(), 0);
        assert_eq!(a.entry_pages(), 0);
    }

    /// A destroyed table's id names nothing: no entries, nothing appended, no second destroy.
    #[test]
    fn a_destroyed_tables_id_names_nothing() {
        let mut a = accelerators();
        let made = Source {
            module: 0,
            resource: 0,
        };
        let table = a.create(OWNER, made).unwrap();
        let id = a.table_of(table).unwrap();
        a.append(id, &[Accel::default(); 3]).unwrap();
        assert!(a.destroy(id));
        assert_eq!(a.entries(id), &[]);
        assert_eq!(
            a.append(id, &[Accel::default()]),
            Err(Failure::InvalidAccelHandle)
        );
        assert!(!a.destroy(id));
        assert_eq!(a.live(), 0);

        // The slot is taken again, its count moved on: the old id and handle name nothing.
        let again = a.create(OWNER, made).unwrap();
        let again_id = a.table_of(again).unwrap();
        assert_eq!((again_id.index, again_id.uniq), (id.index, id.uniq + 1));
        assert_eq!(a.entries(again_id), &[], "a fresh table holds no entry");
        assert_eq!(a.table_of(table), Err(Failure::InvalidAccelHandle));
    }

    /// An id past every slot made, through a handle naming it, finds nothing and panics nowhere
    /// (the old fixed array was indexed unchecked).
    #[test]
    fn an_id_past_the_pool_names_nothing() {
        let mut a = accelerators();
        for forged in [TableId::for_tests(200), Id::new(0xFFFF, 1), Id::new(0, 0)] {
            let handle = a
                .handles
                .insert(None, UserObject::AcceleratorTable(forged))
                .unwrap();
            assert_eq!(a.table_of(handle), Err(Failure::InvalidAccelHandle));
            a.handles.close(handle);
            assert_eq!(a.entries(forged), &[]);
            assert!(!a.destroy(forged));
        }
    }

    /// The pool grows past a chunk, and the process's end takes every table it made.
    #[test]
    fn the_pool_grows_and_ends_with_the_process() {
        let mut a = accelerators();
        let mut tables = std::vec::Vec::new();
        for resource in 0..4 * TABLES_PER_CHUNK as u32 {
            let source = Source {
                module: 0x40_0000,
                resource: 0x40_A000 + 16 * resource,
            };
            tables.push(a.create(OWNER, source).unwrap());
        }
        let other = a
            .create(
                OWNER + 1,
                Source {
                    module: 0,
                    resource: 0,
                },
            )
            .unwrap();
        assert_eq!(a.live(), 4 * TABLES_PER_CHUNK + 1);
        a.destroy_owner(OWNER);
        assert_eq!(a.live(), 1);
        for table in tables {
            assert_eq!(a.table_of(table), Err(Failure::InvalidAccelHandle));
        }
        assert!(a.table_of(other).is_ok());
    }

    /// A table counts against its process's USER quota with every other object it holds: at the
    /// quota, CreateAcceleratorTable fails with ERROR_NO_MORE_USER_HANDLES and leaves no record;
    /// the table's destruction gives its count back.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn create_stops_at_the_process_quota() {
        let mut a = accelerators();
        let source = Source {
            module: 0,
            resource: 0,
        };
        let menu = UserObject::Menu(crate::win32k::menu::MenuId::for_tests(1));
        for _ in 0..9_999 {
            a.handles.insert(Some(OWNER), menu).unwrap();
        }
        let table = a.create(OWNER, source).unwrap();
        assert_eq!(a.handles.user_objects(OWNER), 10_000);
        assert_eq!(a.create(OWNER, source), Err(Failure::NoMoreUserHandles));
        assert_eq!(Failure::NoMoreUserHandles.code(), 1158);
        assert_eq!(a.live(), 1, "the refused table's record freed");
        let id = a.table_of(table).unwrap();
        assert!(a.destroy(id));
        assert_eq!(a.handles.user_objects(OWNER), 9_999);
        assert!(a.create(OWNER, source).is_ok());
    }
}
