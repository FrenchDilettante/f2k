//! The kernel's live page tables and frame database behind the [`Pages`] seam, and its own pages
//! mapped into the running process.

use super::{AddressSpace, Pages};
use crate::mem::phys::{PhysAddr, PhysWord};
use crate::mem::pte::EntryWord;

/// Map `frame`, prepared by the kernel, at `va` in `space` — the running process's — with
/// `protect`: the kernel's own areas (the image, the stacks' first pages, the TEB, the parameters,
/// the stubs), each mapped once inside its region.
pub fn map_prepared(space: &mut AddressSpace, va: u32, frame: PhysAddr, protect: u32) {
    space
        .map_frame(&mut CurrentPages, va, frame, protect)
        .expect("the kernel's own pages map once, inside their regions");
}

/// A zeroed frame of the kernel's, mapped at `va` in `space` (the running process's) with
/// `protect`: the frame, for the caller to fill.
pub fn map_zeroed(space: &mut AddressSpace, va: u32, protect: u32) -> PhysAddr {
    let frame = crate::mem::paging::allocate_frame_phys();
    crate::mem::paging::init_frame(frame, 0, &[]);
    map_prepared(space, va, frame, protect);
    frame
}

/// The live page tables — the running thread's address-space process's: its own process's, or
/// while attached the one it attached to (see [`crate::sched::attach`]) — and the frame database.
pub struct CurrentPages;

impl Pages for CurrentPages {
    fn entry(&self, va: u32) -> EntryWord {
        crate::mem::paging::user_pte(va)
    }

    fn set_entry(&mut self, va: u32, entry: EntryWord) {
        crate::mem::paging::set_user_pte(va, entry);
    }

    fn zeroed_frame(&mut self) -> Option<PhysAddr> {
        // A reserve stays with the kernel: a program that exhausts memory gets an error, never the
        // kernel a panic.
        const KERNEL_RESERVE: u32 = 256;
        let frame = crate::mem::bootmem::with_frame_db(|db| {
            if db.available() <= KERNEL_RESERVE {
                return None;
            }
            db.try_allocate(crate::mem::frame::PRIMARY_COLOR)
        })?;
        crate::mem::paging::init_frame(frame.addr(), 0, &[]);
        Some(frame.addr())
    }

    fn free_frame(&mut self, frame: PhysAddr) {
        crate::mem::bootmem::with_frame_db(|db| {
            let fid = frame.pfn();
            // A frame on a backing list (a transition entry's, dropped without being read back)
            // comes off it first.
            let listed = matches!(
                db.entry(fid).state,
                crate::mem::frame::FrameState::Standby
                    | crate::mem::frame::FrameState::Modified
                    | crate::mem::frame::FrameState::ModifiedNoWrite
            );
            if listed {
                db.unlink(fid);
            }
            // A transition entry's frame came off its list still holding the entry's hold: with
            // the hold dropped the frame has no holder left, so it goes back to the pool.
            if db.unshare(fid) || (listed && db.entry(fid).share_count == 0) {
                db.release(fid, crate::mem::frame::FrameState::Free);
            }
        });
    }

    fn share_frame(&mut self, frame: PhysAddr) {
        crate::mem::bootmem::with_frame_db(|db| db.share(frame.pfn()));
    }

    fn frame_shared(&self, frame: PhysAddr) -> bool {
        crate::mem::bootmem::with_frame_db(|db| db.entry(frame.pfn()).share_count > 0)
    }

    fn copy_frame(&mut self, from: PhysAddr, to: PhysAddr) {
        crate::mem::paging::copy_frame(from, to);
    }

    fn frame_word(&self, frame: PhysAddr, index: u32) -> PhysWord {
        crate::mem::paging::read_frame_word(frame, index as usize)
    }

    fn set_frame_word(&mut self, frame: PhysAddr, index: u32, value: PhysWord) {
        crate::mem::paging::write_frame(
            frame,
            index as usize * core::mem::size_of::<PhysWord>(),
            &value.to_le_bytes(),
        );
    }

    fn activate_frame(&mut self, frame: PhysAddr) {
        crate::mem::bootmem::with_frame_db(|db| {
            let fid = frame.pfn();
            if matches!(
                db.entry(fid).state,
                crate::mem::frame::FrameState::Standby
                    | crate::mem::frame::FrameState::Modified
                    | crate::mem::frame::FrameState::ModifiedNoWrite
            ) {
                db.unlink(fid);
            }
            // The transition entry the frame was held for is being re-faulted: its hold drops.
            db.unshare(fid);
        });
    }

    fn fill_frame(&mut self, frame: PhysAddr, bytes: &[u8]) {
        crate::mem::paging::write_frame(frame, 0, bytes);
    }

    fn link_frame(&mut self, frame: PhysAddr, table: PhysAddr, slot: u32) {
        let prototype = crate::mem::frame::Prototype::new(table.pfn(), slot);
        crate::mem::bootmem::with_frame_db(|db| db.link_prototype(frame.pfn(), prototype));
    }

    fn reclaim_frame(&mut self, frame: PhysAddr, table: PhysAddr, slot: u32) -> bool {
        let prototype = crate::mem::frame::Prototype::new(table.pfn(), slot);
        crate::mem::bootmem::with_frame_db(|db| db.reclaim_prototype(frame.pfn(), prototype))
    }

    fn cache_frame(&mut self, frame: PhysAddr) -> bool {
        crate::mem::bootmem::with_frame_db(|db| db.park_prototype(frame.pfn()))
    }

    fn discard_backing(&mut self, slot: u32) {
        let _ = crate::mem::pagingfile::with_paging_file(|file| {
            let slot = u64::from(slot);
            if file.is_allocated(slot) {
                file.free_slot(slot);
            }
        });
    }
}
