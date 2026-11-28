//! The scratch window (Windows' hyperspace) and the frame access through it.

use core::arch::asm;

use super::{self_map, PAGE_SIZE, PT_ENTRIES, SCRATCH_VA};
use crate::mem::phys::{PhysAddr, PhysWord};
use crate::mem::pte::{EntryWord, Pte};
use crate::mem::{tlb, tlb::Reach, with_database};

/// Bytes per page, as a length.
const PAGE_BYTES: usize = PAGE_SIZE as usize;

/// The scratch window (Windows' hyperspace): one page of kernel address space, [`SCRATCH_VA`],
/// that aliases whichever frame the kernel is reading or writing, so a fresh frame can be zeroed
/// and filled before it is mapped anywhere else, and a dead process's tables read without mapping
/// them.
///
/// The system has one, in the memory manager's database ([`crate::mem`]): its borrow holds the
/// database cell's lock (the PFN lock), which makes it the window's only user on every processor,
/// at the high level, so nothing runs on the user's processor between pointing the window at a
/// frame and the last access through it; the page [`ScratchWindow::map`] hands out lives no longer
/// than that borrow. Each use flushes the window on its own processor ([`Reach::ThisProcessor`]),
/// so a translation another processor kept from its last use is never used. A frame's contents
/// come in or go out through the caller's buffers, never across a wait (a disk read).
#[cfg(target_arch = "x86")]
pub struct ScratchWindow {
    _one: (),
}

#[cfg(target_arch = "x86")]
impl ScratchWindow {
    /// The window: one exists, the memory manager's database's.
    pub(in crate::mem) const fn new() -> Self {
        ScratchWindow { _one: () }
    }

    /// Point the window at `frame_phys` and flush its old translation. The hardware flag is
    /// checked, not only the level.
    ///
    /// # Panics
    ///
    /// `frame_phys` is not page-aligned, or interrupts are enabled.
    fn point_at(&mut self, frame_phys: PhysAddr) {
        assert!(frame_phys.is_page_aligned(), "frame not page-aligned");
        assert!(
            interrupts_masked(),
            "the scratch window used with interrupts enabled"
        );
        self_map::set_pte(SCRATCH_VA, Pte::kernel_rw(frame_phys));
        tlb::flush_single(SCRATCH_VA, Reach::ThisProcessor);
    }

    /// The frame at `frame_phys`, as bytes, until the window is next used.
    pub fn map(&mut self, frame_phys: PhysAddr) -> &mut [u8; PAGE_BYTES] {
        self.point_at(frame_phys);
        // SAFETY: the window maps exactly `frame_phys`, page-aligned and page-length, at
        // SCRATCH_VA from the line above. The result borrows the system's one window mutably, so
        // no other reference into the window exists while it lives, and nothing re-points the
        // window meanwhile (that takes the window too).
        unsafe { &mut *(SCRATCH_VA as *mut [u8; PAGE_BYTES]) }
    }

    /// The frame at `frame_phys`, as entries (a directory or a page table), until the window is
    /// next used.
    pub fn map_words(&mut self, frame_phys: PhysAddr) -> &mut [EntryWord; PT_ENTRIES] {
        self.point_at(frame_phys);
        // SAFETY: as in `map`; the window's address is page-aligned, so aligned for words.
        unsafe { &mut *(SCRATCH_VA as *mut [EntryWord; PT_ENTRIES]) }
    }

    /// Zero the frame at `frame_phys`, then copy `bytes` in at `offset` (tables: empty slice; image
    /// pages: bytes; data pages: zero fill).
    pub fn init_frame(&mut self, frame_phys: PhysAddr, offset: usize, bytes: &[u8]) {
        assert!(
            offset + bytes.len() <= PAGE_BYTES,
            "write past the end of the frame"
        );
        let page = self.map(frame_phys);
        // A zero fill compiles to one call of the string-instruction `memset`, a debug build
        // included; a byte loop would stretch every page allocation there.
        *page = [0; PAGE_BYTES];
        page[offset..][..bytes.len()].copy_from_slice(bytes);
    }

    /// Copy `bytes` into the frame at `frame_phys` at `offset`, without zeroing the rest (unlike
    /// [`ScratchWindow::init_frame`]).
    pub fn write_frame(&mut self, frame_phys: PhysAddr, offset: usize, bytes: &[u8]) {
        assert!(
            offset + bytes.len() <= PAGE_BYTES,
            "write past the end of the frame"
        );
        self.map(frame_phys)[offset..][..bytes.len()].copy_from_slice(bytes);
    }

    /// Copy `out.len()` bytes of the frame at `frame_phys`, from `offset`, into `out`.
    pub fn read_frame(&mut self, frame_phys: PhysAddr, offset: usize, out: &mut [u8]) {
        assert!(
            offset + out.len() <= PAGE_BYTES,
            "read past the end of the frame"
        );
        out.copy_from_slice(&self.map(frame_phys)[offset..][..out.len()]);
    }

    /// Physical word `index` of the frame at `frame_phys`: a frame holding frames' addresses (a
    /// section's frame table), [`PhysWord`]s.
    ///
    /// # Panics
    ///
    /// `index` past the frame's end.
    pub fn read_word(&mut self, frame_phys: PhysAddr, index: usize) -> PhysWord {
        const WORD: usize = core::mem::size_of::<PhysWord>();
        assert!(
            index < PAGE_BYTES / WORD,
            "word index past the end of the frame"
        );
        let bytes = &self.map(frame_phys)[index * WORD..][..WORD];
        PhysWord::from_le_bytes(bytes.try_into().expect("one word"))
    }

    /// The entries of the frame at `frame_phys` (a directory or a page table) from `first` on, as
    /// many as `out` holds.
    ///
    /// # Panics
    ///
    /// The entries run past the frame's end.
    pub fn read_words(&mut self, frame_phys: PhysAddr, first: usize, out: &mut [EntryWord]) {
        assert!(
            first + out.len() <= PT_ENTRIES,
            "words past the end of the frame"
        );
        out.copy_from_slice(&self.map_words(frame_phys)[first..][..out.len()]);
    }
}

/// Whether the processor's interrupt flag is clear (EFLAGS, read through the stack).
#[cfg(target_arch = "x86")]
fn interrupts_masked() -> bool {
    let flags: u32;
    // SAFETY: pushes EFLAGS and pops it into a register; nothing else changes.
    unsafe {
        asm!("pushfd", "pop {}", out(reg) flags, options(preserves_flags));
    }
    flags & (1 << 9) == 0
}

/// Zero a freshly allocated frame through the scratch window, then copy `bytes` at `offset`: the
/// bridge to [`ScratchWindow::init_frame`] for code that does not hold the memory manager's
/// database.
#[cfg(target_arch = "x86")]
pub fn init_frame(frame_phys: PhysAddr, offset: usize, bytes: &[u8]) {
    with_database(|database| database.scratch.init_frame(frame_phys, offset, bytes));
}

/// Patch `bytes` into a frame at `offset` without zeroing (unlike [`init_frame`]); for building a
/// page in pieces. The bridge to [`ScratchWindow::write_frame`].
#[cfg(target_arch = "x86")]
pub fn write_frame(frame_phys: PhysAddr, offset: usize, bytes: &[u8]) {
    with_database(|database| database.scratch.write_frame(frame_phys, offset, bytes));
}

/// Read `out.len()` bytes of a frame at `offset`, through the scratch window. The bridge to
/// [`ScratchWindow::read_frame`].
#[cfg(target_arch = "x86")]
pub fn read_frame(frame_phys: PhysAddr, offset: usize, out: &mut [u8]) {
    with_database(|database| database.scratch.read_frame(frame_phys, offset, out));
}

/// Copy a whole frame's contents into another (a copy-on-write's private copy), through the
/// scratch window a chunk at a time.
#[cfg(target_arch = "x86")]
pub fn copy_frame(from_phys: PhysAddr, to_phys: PhysAddr) {
    let mut chunk = [0u8; 512];
    for offset in (0..PAGE_BYTES).step_by(chunk.len()) {
        read_frame(from_phys, offset, &mut chunk);
        write_frame(to_phys, offset, &chunk);
    }
}

/// Read physical word `index` of `frame_phys` through the scratch window, the one-page alias of any
/// frame: a section's frame table, mapped nowhere. The bridge to [`ScratchWindow::read_word`].
///
/// # Panics
///
/// `index` past the frame's end.
#[cfg(target_arch = "x86")]
pub fn read_frame_word(frame_phys: PhysAddr, index: usize) -> PhysWord {
    with_database(|database| database.scratch.read_word(frame_phys, index))
}

/// The entries of the directory or page table at `table` from `first` on, as many as `out` holds,
/// through the scratch window, pointed at the table once: the teardown walk's read of a dead
/// process's tables, which are mapped nowhere. An entry is a word ([`ENTRY_BYTES`]).
///
/// # Panics
///
/// The entries run past the table's end.
#[cfg(target_arch = "x86")]
pub fn read_table_entries(table: PhysAddr, first: usize, out: &mut [EntryWord]) {
    with_database(|database| database.scratch.read_words(table, first, out))
}
