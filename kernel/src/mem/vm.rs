//! The user address space: reservations, committed pages and their protections — what VirtualAlloc,
//! VirtualFree, VirtualProtect and VirtualQuery see — and the one writer of user page-table
//! entries.
//!
//! A process's address space is its regions — each a reservation `[base, base + size)` with its
//! allocation protection and a kind (private, a mapped view, an image), its record holding its view
//! when it is one (Windows 2000's VADs: address-ordered, grown on demand, no fixed count) — and the
//! page tables, which hold each page's state as [`pte`] classifies it. A committed page the program
//! may touch is usually a present entry naming its frame, its exact protection in the entry's three
//! software bits (zero: "read-write if writable, else read-only", for entries written before the
//! protection was recorded). A committed page not mapped yet is a demand-zero entry: the committed
//! marker, no frame; the first touch faults a zeroed frame in. A committed page the program may not
//! touch (PAGE_NOACCESS, a guard page) is a non-present entry that still names its frame, marked
//! committed, its protection (guard flag apart) in the same bits. An uncommitted page has no entry.
//!
//! Every user page lies in a region: the loader seeds the image and the system areas before it maps
//! anything, and every mapping, commit, guard and release goes through [`AddressSpace`], so a
//! query, a release and the teardown all see every page. `paging` keeps only the raw entry access,
//! reached through the [`Pages`] seam ([`CurrentPages`] on target, a fake in the tests).
//!
//! Reservations start on the 64 KiB granularity and cover whole pages; one without an address takes
//! the lowest free range that fits. An eager commit ([`AddressSpace::commit`], the kernel's own
//! pages: stacks) maps and zeroes its pages; a demand commit ([`AddressSpace::commit_demand`], the
//! services' MEM_COMMIT) only writes demand-zero entries. Committing a committed page keeps its
//! contents and takes the new protection either way. A query reports the page's region and the run
//! of pages after it in the same state and protection, within the region; outside every region,
//! free memory up to the next region.
//!
//! Region kinds are what a query reports as the type; the services (`nt::memory`, `nt::section`)
//! decide what each kind refuses. A view's kind carries its [`Maximum`] (NT's VAD holds the same
//! against its section): what its pages may be given, and whether a writable protection writes its
//! section or stays copy-on-write.
//!
//! A frame may have several holders: a data section or an image segment owns its frames
//! ([`SectionFrames`]) and each view of it maps them; a system DLL's pages are the kernel's, each
//! process mapping them. The frame database counts the holders; the frame goes back with the last.
//! Copy-on-write pages (PAGE_WRITECOPY, an image's writable sections, FILE_MAP_COPY views) are
//! read-only to the hardware: the first write makes the page private (a copy of a frame others
//! still map, or the frame itself when it is the page's alone) and read-write, as the platform
//! reports it ([`copy_on_write`]). A writable protection over a frame others hold is copy-on-write
//! in fact, unless the page is a view's that may write its section ([`Maximum::Write`]).

mod commit;
#[cfg(target_arch = "x86")]
mod current;
mod entries;
mod map;
mod protect;
mod query;
mod reserve;
mod section_frames;
mod vads;
mod views;

#[cfg(target_arch = "x86")]
pub use current::{map_prepared, map_zeroed, CurrentPages};
pub use entries::{
    committed_entry,
    copy_on_write,
    decode,
    encode,
    fire_guard,
    map_demand_zero,
    map_named_frame,
    name_page_file,
    names_frame,
    soften_to_transition,
    valid_protect,
};
pub use reserve::Placement;
pub use section_frames::SectionFrames;
use vads::Vads;

use super::phys::{PhysAddr, PhysWord};
use super::pte::EntryWord;
use super::quota::CommitQuota;

/// The page size and the allocation granularity.
pub const PAGE: u32 = 0x1000;
pub const GRANULARITY: u32 = 0x1_0000;
/// The application range: from 64 KiB up to (not including) the last 64 KiB below 2 GiB.
pub const USER_LOW: u32 = 0x0001_0000;
pub const USER_HIGH: u32 = 0x7FFF_0000;

/// The protections.
pub const PAGE_NOACCESS: u32 = 0x01;
pub const PAGE_READONLY: u32 = 0x02;
pub const PAGE_READWRITE: u32 = 0x04;
pub const PAGE_WRITECOPY: u32 = 0x08;
pub const PAGE_EXECUTE: u32 = 0x10;
pub const PAGE_EXECUTE_READ: u32 = 0x20;
pub const PAGE_EXECUTE_READWRITE: u32 = 0x40;
pub const PAGE_EXECUTE_WRITECOPY: u32 = 0x80;
pub const PAGE_GUARD: u32 = 0x100;
pub const PAGE_NOCACHE: u32 = 0x200;

/// The states and kinds a query reports.
pub const MEM_COMMIT: u32 = 0x1000;
pub const MEM_RESERVE: u32 = 0x2000;
pub const MEM_FREE: u32 = 0x1_0000;
pub const MEM_PRIVATE: u32 = 0x2_0000;
pub const MEM_MAPPED: u32 = 0x4_0000;
pub const MEM_IMAGE: u32 = 0x100_0000;

/// The most zero bits a placement takes (Windows 2000's MM_MAXIMUM_ZERO_BITS).
pub const MAXIMUM_ZERO_BITS: u32 = 21;

/// How many frame addresses one frame table holds: a page of [`PhysWord`]s (1024 without PAE).
pub const TABLE_SLOTS: u32 = PAGE / core::mem::size_of::<PhysWord>() as u32;

/// How many frame tables a section holds: each a frame of [`TABLE_SLOTS`] frame addresses (4 MiB
/// of section without PAE).
pub const SECTION_TABLES: usize = 64;

/// The largest section: what its frame tables can name.
pub const SECTION_MAX: u64 = SECTION_TABLES as u64 * TABLE_SLOTS as u64 * PAGE as u64;

/// What a region is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Private,
    /// A mapped view: its pages map its section's frames, as far as its maximum lets them.
    Mapped(Maximum),
    Image,
    /// Private memory the kernel seeded and maps itself (the TEBs, the PEB, the shared data page):
    /// MEM_PRIVATE to a query, but secured, as Windows 2000's PEB and TEB VADs are; no program
    /// commits, frees or reprotects its pages.
    System,
}

impl Kind {
    fn mem_type(self) -> u32 {
        match self {
            Kind::Private | Kind::System => MEM_PRIVATE,
            Kind::Mapped(_) => MEM_MAPPED,
            Kind::Image => MEM_IMAGE,
        }
    }
}

/// A data view's maximum protection, settled at mapping from its section's protection, the handle's
/// access and the view's protection (`nt::section`): what a protection change may give its pages,
/// as Windows 2000's MiProtectVirtualMemory checks (MmCompatibleProtectionMask). A data section
/// never executes, so no view takes an executable protection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Maximum {
    /// The section's frames are the view's to write: a read-write section, through a handle
    /// granted SECTION_MAP_WRITE, in a view not mapped copy-on-write.
    Write,
    /// A copy-on-write view of such a section: a writable protection is taken, but stays
    /// copy-on-write, so a write lands in a page of the process's own.
    CopyOnWrite,
    /// A view of a section made read-only or copy-on-write, or through a handle without
    /// SECTION_MAP_WRITE: no writable protection (STATUS_SECTION_PROTECTION); copy-on-write is.
    Read,
}

impl Maximum {
    /// Whether a view of this maximum may take `protect` (its guard and cache bits aside).
    pub fn allows(self, protect: u32) -> bool {
        match protect & 0xFF {
            PAGE_NOACCESS | PAGE_READONLY | PAGE_WRITECOPY => true,
            PAGE_READWRITE => self != Maximum::Read,
            _ => false,
        }
    }
}

/// One reservation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Region {
    pub base: u32,
    pub size: u32,
    pub alloc_protect: u32,
    pub kind: Kind,
}

/// Why an operation failed (each service reports it as its own status: `nt::memory`,
/// `nt::section`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VmError {
    /// The range is taken, not reserved, not committed, or not a region's base.
    InvalidAddress,
    /// A zero size, or a range outside the application range.
    InvalidParameter,
    /// No free range, no region record, or no frame.
    NoMemory,
}

/// What a query reports (MEMORY_BASIC_INFORMATION).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Info {
    pub base: u32,
    pub allocation_base: u32,
    pub allocation_protect: u32,
    pub size: u32,
    pub state: u32,
    pub protect: u32,
    pub mem_type: u32,
}

/// The page tables and the frame database, as the address space reaches them.
pub trait Pages {
    /// The entry for user page `va`.
    fn entry(&self, va: u32) -> EntryWord;
    /// Write the entry for user page `va`.
    fn set_entry(&mut self, va: u32, entry: EntryWord);
    /// A zeroed frame, or none when memory is exhausted. Its allocator is its one holder.
    fn zeroed_frame(&mut self) -> Option<PhysAddr>;
    /// Drop one holder of a frame: the frame goes back with its last.
    fn free_frame(&mut self, frame: PhysAddr);
    /// Count one more holder of a frame (a view mapping its section's frame).
    fn share_frame(&mut self, frame: PhysAddr);
    /// Whether a frame has holders besides the one asking.
    fn frame_shared(&self, frame: PhysAddr) -> bool;
    /// Copy a frame's contents into another.
    fn copy_frame(&mut self, from: PhysAddr, to: PhysAddr);
    /// Word `index` of a frame holding physical words (a section's frame table: frames'
    /// addresses, [`TABLE_SLOTS`] of them).
    fn frame_word(&self, frame: PhysAddr, index: u32) -> PhysWord;
    /// Write word `index` of such a frame.
    fn set_frame_word(&mut self, frame: PhysAddr, index: u32, value: PhysWord);
    /// Take the frame a transition entry names back into use: off its backing list if on one, the
    /// entry's hold ([`FrameDb::share`]) dropped. No-op when the frame is not listed and unheld.
    fn activate_frame(&mut self, frame: PhysAddr) {
        let _ = frame;
    }
    /// Fill a fresh frame's whole page from `bytes` (a page-in's read): word by word through the
    /// frame-word seam by default.
    fn fill_frame(&mut self, frame: PhysAddr, bytes: &[u8]) {
        let width = core::mem::size_of::<PhysWord>();
        for (index, word) in bytes.chunks_exact(width).enumerate() {
            self.set_frame_word(
                frame,
                index as u32,
                PhysWord::from_le_bytes(word.try_into().expect("one word")),
            );
        }
    }
    /// Release the backing-store slot a dropped paging-file entry named.
    fn discard_backing(&mut self, slot: u32) {
        let _ = slot;
    }
    /// Link a section's new frame to the slot `slot` of the frame table `table` naming it: the
    /// back-link a cached image segment's frame keeps on Standby ([`SectionFrames::park`]).
    fn link_frame(&mut self, frame: PhysAddr, table: PhysAddr, slot: u32) {
        let _ = (frame, table, slot);
    }
    /// A parked segment's frame back into use for slot `slot` of `table`: true when it still is
    /// that slot's (off Standby, no read), false when the allocator handed it out meanwhile.
    fn reclaim_frame(&mut self, frame: PhysAddr, table: PhysAddr, slot: u32) -> bool {
        let _ = (frame, table, slot);
        true
    }
    /// A segment's last reference went: it drops its hold on its frame for the cache. With no
    /// other holder the frame waits on Standby, still linked to its slot (true); with one, the
    /// frame stays with it, the segment's hold dropped (false).
    fn cache_frame(&mut self, frame: PhysAddr) -> bool {
        self.free_frame(frame);
        false
    }
}

fn page_down(va: u32) -> u32 {
    va & !(PAGE - 1)
}

fn page_up(va: u64) -> u64 {
    (va + PAGE as u64 - 1) & !(PAGE as u64 - 1)
}

/// The pages a space's region records grow from: the nonpaged pool on target, the host allocator
/// in the host builds (whose tests may hand a space a budgeted one: [`AddressSpace::on`]).
#[cfg(target_arch = "x86")]
pub type KernelPages = crate::slots::NonpagedPages;
#[cfg(not(target_arch = "x86"))]
pub type KernelPages = crate::slots::HostPages;

/// One mapped view: its region's base, the section offset (zero for an image), and the data section
/// or image segment whose frames it maps (referenced for as long as it is mapped).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct View {
    pub base: u32,
    pub offset: u32,
    pub mapping: crate::ob::Mapping,
}

/// A process's regions — each with its mapped view, when it is one (on NT, the VADs a view's
/// section hangs off) — and its commit quota. No region is the empty space, with nothing charged.
pub struct AddressSpace {
    vads: Vads,
    /// The process's commit charge against the system's commit limit (see [`super::quota`]),
    /// taken from the limit when the space is made for a process ([`Self::reset`]): a commit
    /// charges it, a decommit or release discharges it. Guarded by the space's own lock, like the
    /// regions and views.
    pub quota: CommitQuota,
}

impl AddressSpace {
    /// The empty space, holding no page: a process record's from the kernel's build on, and the
    /// tests'.
    pub const fn new() -> AddressSpace {
        AddressSpace::on(&crate::slots::KERNEL_PAGES)
    }

    /// The empty space, its region records growing from `pages`: a test's, whose budget makes a
    /// reservation find no page.
    pub const fn on(pages: &'static KernelPages) -> AddressSpace {
        AddressSpace {
            vads: Vads::on(pages),
            quota: CommitQuota::new(0),
        }
    }

    /// Write the empty space at `space`: the in-place form of [`Self::new`], for a space built
    /// inside a process record at its final address.
    ///
    /// # Safety
    ///
    /// `space` is valid for writes and aligned; its previous contents are overwritten, not dropped.
    pub unsafe fn write_empty(space: *mut AddressSpace) {
        // SAFETY: the caller's contract.
        unsafe { space.write(AddressSpace::new()) };
    }

    /// The bytes every region reserves together (VM_COUNTERS' VirtualSize).
    pub fn reserved_size(&self) -> u32 {
        self.vads.all().iter().map(|vad| vad.region.size).sum()
    }

    /// Empty the space in place, whatever it held, its records' pages given back: a process record
    /// taken for a new process. The commit quota starts over at the system's commit limit
    /// ([`super::system_commit_limit`]).
    pub fn reset(&mut self) {
        self.vads.clear();
        self.quota = CommitQuota::new(super::system_commit_limit());
    }

    /// Forget every region, their records' pages given back: the teardown's, once the views have
    /// gone and the page tables' walk has given every page back.
    pub fn forget_regions(&mut self) {
        self.vads.clear();
    }

    /// The region containing `va`.
    pub fn region_at(&self, va: u32) -> Option<Region> {
        let index = self.vads.holding(va)?;
        Some(self.vads.all()[index].region)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::testkit::{space, view_region, FakePages as Fake};

    /// The reserved size counts every reservation.
    #[test]
    fn the_reserved_size_counts_every_reservation() {
        let mut vm = space();
        vm.reserve(None, 0x3000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.reserve(None, 0x1_0000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        assert_eq!(vm.reserved_size(), 0x1_3000);
    }

    /// The kernel empties a space in place: every record ends up empty, whatever was there.
    #[test]
    fn the_empty_space_is_written_in_place() {
        let mut vm = space();
        vm.reserve(None, 0x1000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        let section = crate::ob::Mapping::Section(crate::ob::ObjectId {
            kind: crate::ob::ObjectType::Section,
            index: 1,
            generation: 0,
        });
        view_region(&mut vm, 0x30_0000);
        assert!(vm.add_view(0x30_0000, section));
        vm.reset();
        assert_eq!(vm.region_at(USER_LOW), None);
        assert_eq!(
            vm.query(&Fake::default(), USER_LOW).size,
            USER_HIGH - USER_LOW
        );
        assert_eq!(vm.view_at(0x30_0000), None);
        // In place, over whatever was there.
        let mut space = core::mem::MaybeUninit::<AddressSpace>::uninit();
        // SAFETY: a space's room, written whole.
        let space = unsafe {
            AddressSpace::write_empty(space.as_mut_ptr());
            space.assume_init_mut()
        };
        assert_eq!(space.region_at(USER_LOW), None);
        assert_eq!(space.reserved_size(), 0);
    }
}
