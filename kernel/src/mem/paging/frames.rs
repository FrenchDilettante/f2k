//! Frames for the page tables and their callers, through the memory manager's database.

use super::ScratchWindow;
use crate::mem::frame::{FrameDb, PRIMARY_COLOR};
use crate::mem::phys::{Pfn, PhysAddr};
use crate::mem::with_database;

/// Try to allocate one frame, physical address, through the database; none when the frame database
/// has none left (a status for the caller, not a panic). The bridge to [`try_allocate_frame`].
#[cfg(target_arch = "x86")]
pub fn try_allocate_frame_phys() -> Option<PhysAddr> {
    with_database(|database| try_allocate_frame(database.frames()))
}

/// Release the frame at `frame_phys` back to the frame database as free (its mapping is the
/// caller's to remove first). The bridge to [`FrameDb::release`].
#[cfg(target_arch = "x86")]
pub fn release_frame_phys(frame_phys: PhysAddr) {
    assert!(frame_phys.is_page_aligned(), "frame not page-aligned");
    with_database(|database| {
        database
            .frames()
            .release(frame_phys.pfn(), crate::mem::frame::FrameState::Free)
    });
}

/// Allocate one frame, physical address. The database never zeroes frames: the contents are
/// undefined until the caller runs [`init_frame`], as every frame handed to user space does.
///
/// # Panics
///
/// The frame database is empty.
#[cfg(target_arch = "x86")]
pub fn allocate_frame_phys() -> PhysAddr {
    crate::mem::bootmem::with_frame_db(allocate_in)
}

/// [`allocate_frame_phys`]'s work, on the frame database the caller holds.
#[cfg(target_arch = "x86")]
pub(super) fn allocate_in(frames: &mut FrameDb) -> PhysAddr {
    frames.allocate(PRIMARY_COLOR).addr()
}

/// A fresh page table: a frame from `frames`, zeroed through `scratch` while it is still
/// unreachable, so no garbage entry ever becomes walkable.
#[cfg(target_arch = "x86")]
pub(super) fn new_table_in(frames: &mut FrameDb, scratch: &mut ScratchWindow) -> PhysAddr {
    let table_phys = allocate_in(frames);
    scratch.init_frame(table_phys, 0, &[]);
    table_phys
}

/// A frame for a nonpaged pool page, from `frames`; none when the frame database has none left
/// (the pool's caller answers that as a status, not a panic).
#[cfg(target_arch = "x86")]
pub fn try_allocate_frame(frames: &mut FrameDb) -> Option<PhysAddr> {
    frames.try_allocate(PRIMARY_COLOR).map(Pfn::addr)
}
