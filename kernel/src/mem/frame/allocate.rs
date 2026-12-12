// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! Allocation: a zeroed frame or any frame, by color preference, falling back to Standby.

use super::super::phys::Pfn;
use super::{FrameDb, FrameFlags, FrameHooks, FrameState, Link};

impl<H: FrameHooks> FrameDb<H> {
    /// Remove the oldest allocatable frame from the Standby list and return it, or none when every
    /// standby frame is held. Like [`Self::pop`] for Standby, but skipping shared frames — the
    /// allocator never hands out a frame a transition entry still names.
    fn pop_standby(&mut self) -> Option<Pfn> {
        if self.standby.total == 0 {
            return None;
        }
        let mut cur = self.standby.head;
        let mut budget = self.frames.len() as u32 + 1;
        while let Some(frame) = cur {
            if budget == 0 {
                panic!("standby chain does not terminate");
            }
            budget -= 1;
            if self.entry(frame).share_count != 0 {
                cur = self.entry(frame).next.get();
                continue;
            }
            assert!(
                !self
                    .entry(frame)
                    .flags
                    .contains(FrameFlags::REMOVAL_REQUESTED),
                "allocating a frame flagged for removal"
            );
            self.stitch_around(frame, FrameState::Standby);
            self.removal_accounting(FrameState::Standby, frame, true);
            let entry = self.entry_mut(frame);
            entry.state = FrameState::Active;
            entry.flags = FrameFlags::empty();
            entry.set_prototype(None);
            entry.next_color = Link::NONE;
            return Some(frame);
        }
        None
    }

    /// Allocate a zeroed frame, preferring color `color`.
    ///
    /// Preference order: the Zeroed list (requested color, then any), the Free list (requested
    /// color, then any, zeroing on demand), then Standby (zeroing on demand, skipping the frames a
    /// transition entry holds). Panics if nothing is available.
    pub fn allocate_zeroed(&mut self, color: u32) -> Pfn {
        assert!(self.available != 0, "no frames are available");
        assert!((color as usize) < self.colors, "color out of range");
        let color = color as usize;

        // Zeroed, matching color.
        if let Some(frame) = self.buckets.inner[Self::color_table(FrameState::Zeroed)][color].head {
            self.pop_colored(frame);
            return frame;
        }
        // Zeroed, any color (the list head is its own chain head).
        if let Some(frame) = self.zeroed.head {
            self.pop_colored(frame);
            return frame;
        }
        // Free, matching color, then any: zero on demand.
        if let Some(frame) = self.buckets.inner[Self::color_table(FrameState::Free)][color].head {
            self.pop_colored(frame);
            self.zero_and_stamp(frame);
            return frame;
        }
        if let Some(frame) = self.free.head {
            self.pop_colored(frame);
            self.zero_and_stamp(frame);
            return frame;
        }

        // Both colored lists are empty by chain; their totals must agree.
        assert_eq!(
            self.zeroed.total, 0,
            "zeroed chain is empty but the list is not"
        );
        assert_eq!(
            self.free.total, 0,
            "free chain is empty but the list is not"
        );

        match self.pop_standby() {
            Some(frame) => {
                self.zero_and_stamp(frame);
                frame
            }
            None => panic!("no frames are available: every standby frame is held"),
        }
    }

    /// Allocate any frame, as [`FrameDb::try_allocate`], for the callers that cannot run out (the
    /// boot's, and the kernel's own tables and stacks).
    ///
    /// # Panics
    ///
    /// Nothing is available.
    pub fn allocate(&mut self, color: u32) -> Pfn {
        self.try_allocate(color).expect("no frames are available")
    }

    /// Allocate any frame, preferring color `color` and non-zeroed content (no zeroing is ever
    /// requested); none when nothing is available.
    ///
    /// Preference order: the Free list (requested color, then any), the Zeroed list (requested
    /// color, then any), then Standby (skipping the frames a transition entry holds).
    pub fn try_allocate(&mut self, color: u32) -> Option<Pfn> {
        if self.available == 0 {
            return None;
        }
        assert!((color as usize) < self.colors, "color out of range");
        let color = color as usize;

        // Free, matching color.
        if let Some(frame) = self.buckets.inner[Self::color_table(FrameState::Free)][color].head {
            self.pop_colored(frame);
            return Some(frame);
        }
        // Zeroed, matching color.
        if let Some(frame) = self.buckets.inner[Self::color_table(FrameState::Zeroed)][color].head {
            self.pop_colored(frame);
            return Some(frame);
        }
        // Free, then zeroed, any color.
        if let Some(frame) = self.free.head {
            self.pop_colored(frame);
            return Some(frame);
        }
        if let Some(frame) = self.zeroed.head {
            self.pop_colored(frame);
            return Some(frame);
        }

        // Both colored lists are empty by chain; their totals must agree.
        assert_eq!(
            self.free.total, 0,
            "free chain is empty but the list is not"
        );
        assert_eq!(
            self.zeroed.total, 0,
            "zeroed chain is empty but the list is not"
        );

        // Standby, skipping the frames a transition entry holds; none when every one is held.
        self.pop_standby()
    }

    /// Zero a frame on demand and mark it freshly zeroed.
    fn zero_and_stamp(&mut self, frame: Pfn) {
        self.hooks.zero_frame(frame);
        self.hooks.stamp_zeroed(frame);
    }
}

#[cfg(test)]
mod tests {
    use FrameState::*;

    use super::super::testkit::*;
    use super::super::*;
    use super::*;

    /// A standby frame a transition entry holds (shared) is never handed out: the allocator walks
    /// past it to the oldest unshared standby frame, and answers none when every standby frame is
    /// held — even though they all count as available.
    #[test]
    fn the_allocator_skips_shared_standby_frames() {
        let mut db = new_db();
        release_all(&mut db, Standby, &[10, 14, 18]);
        db.share(Pfn::new(10)); // the head, held by a transition entry
        db.share(Pfn::new(14));
        assert_eq!(db.available(), 3, "held frames still count as available");
        assert_eq!(
            db.try_allocate(PRIMARY_COLOR),
            Some(Pfn::new(18)),
            "the oldest unshared one"
        );
        assert_eq!(db.try_allocate(PRIMARY_COLOR), None, "the rest are held");
        assert_eq!(db.list_total(Standby), 2);
        assert_eq!(db.entry(Pfn::new(10)).state, Standby);
        assert_eq!(db.audit(), Ok(()));

        // allocate_zeroed takes the same path, zeroing the standby frame it gets.
        let mut db = new_db();
        release_all(&mut db, Standby, &[10, 14]);
        db.share(Pfn::new(10));
        assert_eq!(db.allocate_zeroed(PRIMARY_COLOR), Pfn::new(14));
        assert_eq!(db.hooks.zeroed, pfns(&[14]));
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn allocate_zeroed_prefers_matching_color_without_zeroing() {
        let mut db = new_db();
        release_all(&mut db, Zeroed, &[6, 5]);
        let stamps_before = db.hooks.stamped.len();
        assert_eq!(db.allocate_zeroed(1), Pfn::new(5));
        assert!(db.hooks.zeroed.is_empty());
        assert_eq!(db.hooks.stamped.len(), stamps_before);
        // Any-color fallback stays zeroed too.
        assert_eq!(db.allocate_zeroed(0), Pfn::new(6));
        assert!(db.hooks.zeroed.is_empty());
    }

    #[test]
    fn allocate_zeroed_zeroes_free_and_standby_in_fallback() {
        let mut db = new_db();
        release_all(&mut db, Free, &[5]);
        release_all(&mut db, Standby, &[12]);
        let stamps_before = db.hooks.stamped.len();
        assert_eq!(db.allocate_zeroed(1), Pfn::new(5));
        assert_eq!(db.hooks.zeroed, pfns(&[5]));
        assert_eq!(db.hooks.stamped.len(), stamps_before + 1);
        assert_eq!(db.allocate_zeroed(1), Pfn::new(12));
        assert_eq!(db.hooks.restored, pfns(&[12]));
        assert_eq!(db.hooks.zeroed, pfns(&[5, 12]));
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn allocate_prefers_free_and_never_zeroes() {
        let mut db = new_db();
        release_all(&mut db, Free, &[5]);
        release_all(&mut db, Zeroed, &[9]);
        assert_eq!(db.allocate(1), Pfn::new(5));
        assert!(db.hooks.zeroed.is_empty());
        assert_eq!(db.allocate(1), Pfn::new(9));
        assert!(db.hooks.zeroed.is_empty());

        // The zeroed allocation makes the opposite choice on the same state: zeroed over free.
        {
            let mut db = new_db();
            release_all(&mut db, Free, &[5]);
            release_all(&mut db, Zeroed, &[9]);
            assert_eq!(db.allocate_zeroed(1), Pfn::new(9));
        }
    }

    #[test]
    #[should_panic(expected = "no frames are available")]
    fn allocate_zeroed_on_empty_database_panics() {
        let mut db = new_db();
        db.allocate_zeroed(0);
    }

    #[test]
    #[should_panic(expected = "no frames are available")]
    fn allocate_on_empty_database_panics() {
        let mut db = new_db();
        db.allocate(0);
    }

    /// The fallible allocation answers an empty database with none, and takes frames as the
    /// panicking one does otherwise.
    #[test]
    fn try_allocate_reports_an_empty_database() {
        let mut db = new_db();
        assert_eq!(db.try_allocate(0), None);
        release_all(&mut db, Free, &[5]);
        assert_eq!(db.try_allocate(0), Some(Pfn::new(5)));
        assert_eq!(db.try_allocate(0), None);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn reclaim_hook_fires_below_the_minimum_on_all_removal_paths() {
        let mut db = new_db();
        db.set_min_free_pages(2);
        release_all(&mut db, Free, &[1, 2, 3]);
        assert_eq!(db.hooks.reclaim, 0); // The release path never fires it.
        assert_eq!(db.allocate(1), Pfn::new(1)); // Colored removal: not below yet.
        assert_eq!(db.hooks.reclaim, 0);
        assert_eq!(db.allocate(1), Pfn::new(2)); // Below the minimum.
        assert_eq!(db.hooks.reclaim, 1);
        db.release(Pfn::new(10), Standby); // Release path stays silent.
        assert_eq!(db.hooks.reclaim, 1);
        db.unlink(Pfn::new(10)); // Unlink path.
        assert_eq!(db.hooks.reclaim, 2);
        db.release(Pfn::new(12), Standby);
        assert_eq!(db.allocate_zeroed(1), Pfn::new(3)); // Free head, zeroed on demand.
        assert_eq!(db.hooks.reclaim, 3);
        assert_eq!(db.audit(), Ok(()));
    }
}
