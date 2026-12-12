// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! Physical frame allocator.
//!
//! The frame database owns one [`FrameEntry`] per physical frame. Frames not in use are linked onto
//! one of six lists, keyed by state: Zeroed, Free, Standby, Modified, ModifiedNoWrite and Bad. The
//! first three count as available (allocatable in some form); the available counter is always
//! exactly the sum of those three list lengths.
//!
//! Zeroed and Free frames are additionally threaded onto per-color chains (color = frame number
//! modulo the color count) so allocation can honor a color preference in constant time. The head of
//! a list is always the head of its own color chain, and every color chain is exactly the
//! subsequence of the list's frames with that color.
//!
//! Policy:
//! - Releasing a frame appends at the tail, so reuse is FIFO. A run of unused frames
//!   ([`FrameDb::release_run`]) is linked in one pass, as releasing each in turn would.
//! - Allocating a zeroed frame prefers Zeroed, then Free, then Standby, requesting zeroing for
//!   frames that were not already zeroed.
//! - Allocating an arbitrary frame prefers Free, then Zeroed, then Standby, and never requests
//!   zeroing.
//! - A standby frame a transition entry holds (its [`FrameDb::share`] count above zero) is never
//!   allocated: the allocator walks past it to the oldest unshared standby frame.
//! - Taking a specific Free/Zeroed frame and unlinking frames from the other lists are separate
//!   operations with separate contracts.
//!
//! Pure bookkeeping over an in-memory table: no unsafe code, no hardware access. The kernel
//! supplies the frame table and its workers through [`FrameHooks`].

mod allocate;
mod audit;
mod entry;
mod holders;
mod lists;
mod release;
mod removal;
#[cfg(test)]
mod testkit;

pub use audit::AuditError;
use entry::Link;
pub use entry::{FrameEntry, FrameFlags, FrameState, Prototype, FRAME_ENTRY_BYTES};
pub use lists::ColorTables;
use lists::FrameList;
pub use removal::UnlinkOutcome;

use super::phys::Pfn;

/// A frame's primary cache color: this platform has one, so the per-frame field stays zero.
pub const PRIMARY_COLOR: u32 = 0;

/// The configured color count's bounds: a power of two in `[MIN_COLOR_COUNT, MAX_COLOR_COUNT]`.
pub const MIN_COLOR_COUNT: usize = 2;
pub const MAX_COLOR_COUNT: usize = 1024;

/// The color count of the kernel and the tests.
pub const DEFAULT_COLOR_COUNT: usize = 4;

/// The frames a physical address reaches: 4 GiB of 4 KiB frames, the 32-bit physical address space
/// of paging without PAE. The boot sizes the frame database from the memory map, up to this many
/// entries; usable memory past it (QEMU's RAM above 4 GiB) is ignored. PAE raises it (36-bit
/// physical addresses, 2^24 frames): a frame number is a [`Pfn`], whose width is
/// [`super::phys::PhysWord`]'s.
pub const PHYSICAL_FRAME_LIMIT: usize = 1 << 20;

/// The allocator's side effects: real workers in the kernel, recorders in the tests; each defaults
/// to nothing.
pub trait FrameHooks {
    /// The frame's contents must be zeroed before it is handed out as a zeroed frame. Fired by
    /// [`FrameDb::allocate_zeroed`] when the frame did not come from the Zeroed list.
    fn zero_frame(&mut self, _frame: Pfn) {}

    /// The frame's contents just became zeroed: either released into the Zeroed list, or zeroed on
    /// demand during allocation.
    fn stamp_zeroed(&mut self, _frame: Pfn) {}

    /// The frame was released from Standby: its transition mapping slot must be restored. Fired on
    /// standby head-removal and on the removal-requested diversion path.
    fn restore_transition(&mut self, _frame: Pfn) {}

    /// Available frames dropped below the configured minimum. The listener should free more frames.
    /// Fired on every removal path that crosses the threshold.
    fn reclaim_frames(&mut self) {}

    /// Available frames reached the low water mark. Fired on the release path whenever the count
    /// becomes exactly the low mark.
    fn available_low(&mut self) {}

    /// Available frames reached the high water mark. Fired on the release path whenever the count
    /// becomes exactly the high mark.
    fn available_high(&mut self) {}

    /// The Free list reached the configured zeroing threshold and no zeroing pass is running. The
    /// listener should drain free frames into the Zeroed list, then call [`FrameDb::zeroing_done`].
    fn zeroing_needed(&mut self) {}
}

/// Hooks that do nothing; the default type parameter of [`FrameDb`].
pub struct NoHooks;

impl FrameHooks for NoHooks {}

/// The physical frame database: frame table, per-state FIFO lists, per-color chains, accounting
/// counters, and hooks.
///
/// The frame table is borrowed for the database's lifetime; the kernel supplies a table sized from
/// the boot memory map, tests leak a boxed slice. Index 0 is reserved; valid frames are
/// 1..table_len.
pub struct FrameDb<H: FrameHooks = NoHooks> {
    frames: &'static mut [FrameEntry],
    buckets: &'static mut ColorTables,
    hooks: H,

    zeroed: FrameList,
    free: FrameList,
    standby: FrameList,
    modified: FrameList,
    modified_no_write: FrameList,
    bad: FrameList,

    colors: usize,
    color_mask: u32,

    /// Sum of the zeroed, free and standby list lengths.
    available: u32,

    /// Below this available count, [`FrameHooks::reclaim_frames`] fires.
    min_free: u32,
    /// When the Free list reaches this length, zeroing is requested.
    zero_threshold: u32,
    /// True while a zeroing pass is running (suppresses re-requests).
    zeroing_armed: bool,
    /// Available-page water marks; hooks fire when the count passes exactly through them on
    /// release.
    low_water: u32,
    high_water: u32,

    /// Transition frame tallies, by share type.
    transition_private: u32,
    transition_shared: u32,
}

impl<H: FrameHooks> FrameDb<H> {
    /// Build a database over `frames` (index 0 reserved) and the color chain heads in `buckets`,
    /// with `colors` colors and the given hooks. Water marks default to 2 (low) and 19 (high); the
    /// free-page minimum and zeroing threshold default to "never".
    pub fn new(
        frames: &'static mut [FrameEntry],
        buckets: &'static mut ColorTables,
        colors: usize,
        hooks: H,
    ) -> Self {
        assert!(
            colors.is_power_of_two() && (MIN_COLOR_COUNT..=MAX_COLOR_COUNT).contains(&colors),
            "color count must be a power of two in [2, 1024]"
        );
        FrameDb {
            frames,
            buckets,
            hooks,
            zeroed: FrameList::default(),
            free: FrameList::default(),
            standby: FrameList::default(),
            modified: FrameList::default(),
            modified_no_write: FrameList::default(),
            bad: FrameList::default(),
            colors,
            color_mask: (colors - 1) as u32,
            available: 0,
            min_free: 0,
            zero_threshold: u32::MAX,
            zeroing_armed: false,
            low_water: 2,
            high_water: 19,
            transition_private: 0,
            transition_shared: 0,
        }
    }

    /// Configure the available-page floor that triggers [`FrameHooks::reclaim_frames`]. Zero (the
    /// default) means never.
    pub fn set_min_free_pages(&mut self, min_free: u32) {
        self.min_free = min_free;
    }

    /// Configure the Free-list length that requests a zeroing pass. `u32::MAX` (the default) means
    /// never.
    pub fn set_zeroing_threshold(&mut self, threshold: u32) {
        self.zero_threshold = threshold;
    }

    /// Clear the zeroing-pass latch once the pass completes, allowing
    /// [`FrameHooks::zeroing_needed`] to fire again.
    pub fn zeroing_done(&mut self) {
        self.zeroing_armed = false;
    }

    /// The frames the database describes (index 0, reserved, included).
    pub fn frame_count(&self) -> u32 {
        self.frames.len() as u32
    }

    /// Total frames that can satisfy allocations (zeroed + free + standby).
    pub fn available(&self) -> u32 {
        self.available
    }

    /// Number of frames on the given list.
    pub fn list_total(&self, state: FrameState) -> u32 {
        self.list(state).total
    }

    /// Read-only access to a frame's entry.
    pub fn entry(&self, frame: Pfn) -> &FrameEntry {
        assert!(
            frame != Pfn::ZERO && frame.index() < self.frames.len(),
            "invalid frame id {:#x}",
            frame
        );
        &self.frames[frame.index()]
    }
}

#[cfg(test)]
mod tests {
    use FrameState::*;

    use super::testkit::*;
    use super::*;

    #[test]
    fn fresh_database_is_empty_and_consistent() {
        let db = new_db();
        assert_eq!(db.available(), 0);
        for state in [Zeroed, Free, Standby, Modified, ModifiedNoWrite, Bad] {
            assert_eq!(db.list_total(state), 0);
        }
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    #[should_panic(expected = "invalid frame id")]
    fn frame_zero_is_rejected() {
        let mut db = new_db();
        db.release(Pfn::new(0), Free);
    }

    #[test]
    #[should_panic(expected = "invalid frame id")]
    fn frame_out_of_range_is_rejected() {
        let mut db = new_db();
        db.release(Pfn::new(TABLE as u32), Free);
    }
}
