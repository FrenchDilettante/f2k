// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! Taking frames off the lists: a list's head, a specific frame of any list, the head of a color
//! chain.

use super::super::phys::Pfn;
use super::{FrameDb, FrameFlags, FrameHooks, FrameState, Link};

/// Result of [`FrameDb::unlink`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlinkOutcome {
    /// The frame was removed from its list.
    Unlinked,
    /// The frame has references with no mappings: an I/O transfer is in flight, so the frame was
    /// left untouched. Retry later.
    Busy,
}

impl<H: FrameHooks> FrameDb<H> {
    /// Remove and return the head frame of the list for `state`.
    ///
    /// Not valid for the Modified list, which is drained by its writer (that path owns the
    /// ordering). The frame's flags are cleared; its color stays. Panics if the list is empty.
    pub fn pop(&mut self, state: FrameState) -> Pfn {
        assert!(
            state != FrameState::Modified,
            "the modified list is drained by its writer, not by allocation"
        );
        assert!(self.list(state).total != 0, "pop from an empty list");
        let frame = self.list(state).head.expect("nonempty list has a head");
        assert!(
            !self
                .entry(frame)
                .flags
                .contains(FrameFlags::REMOVAL_REQUESTED),
            "allocating a frame flagged for removal"
        );

        // Advance the color chain: the list head is its chain's head.
        if state.has_color_chain() {
            let color = self.color_of(frame);
            let next_color = self.entry(frame).next_color.get();
            let bucket = &mut self.buckets.inner[Self::color_table(state)][color];
            assert_eq!(
                bucket.head,
                Some(frame),
                "list head must be the head of its color chain"
            );
            bucket.head = next_color;
            if next_color.is_none() {
                bucket.tail = None;
            }
        }

        let next = self.entry(frame).next.get();
        {
            let list = self.list_mut(state);
            list.total -= 1;
            list.head = next;
            if next.is_none() {
                list.tail = None;
            }
        }
        if let Some(n) = next {
            self.entry_mut(n).prev = Link::NONE;
        }

        // Accounting first (it reads the flags), then clear the frame.
        self.removal_accounting(state, frame, true);
        let entry = self.entry_mut(frame);
        entry.state = FrameState::Active;
        entry.flags = FrameFlags::empty();
        entry.set_prototype(None);
        entry.next_color = Link::NONE;
        frame
    }

    /// Unlink a specific frame from a non-colored list (Standby, Modified, ModifiedNoWrite or Bad).
    ///
    /// If the frame has references and no mappings, an I/O transfer is in flight: the call returns
    /// [`UnlinkOutcome::Busy`] and the list is untouched. The frame's flags are left as they are.
    pub fn unlink(&mut self, frame: Pfn) -> UnlinkOutcome {
        let state = {
            let entry = self.entry(frame);
            if entry.refcount > 0 {
                if entry.share_count == 0 {
                    return UnlinkOutcome::Busy;
                }
                panic!("unlinking a mapped frame with references corrupts the list");
            }
            let state = entry.state;
            assert!(
                !state.has_color_chain(),
                "free/zeroed frames must be taken with take() to keep color chains consistent"
            );
            assert!(
                !entry.flags.contains(FrameFlags::WRITE_IN_PROGRESS)
                    && !entry.flags.contains(FrameFlags::READ_IN_PROGRESS),
                "cannot unlink a frame with I/O in progress"
            );
            assert!(self.list(state).total != 0, "unlinking from an empty list");
            state
        };

        self.stitch_around(frame, state);
        self.removal_accounting(state, frame, false);
        self.entry_mut(frame).state = FrameState::Active;
        UnlinkOutcome::Unlinked
    }

    /// Take a specific frame off the Zeroed or Free list, for callers that need exactly this frame.
    ///
    /// The frame's flags are left as they are; the caller owns the rest of the transition. Panics
    /// if the frame is not on a colored list or not on its color chain.
    pub fn take(&mut self, frame: Pfn) {
        let state = {
            let entry = self.entry(frame);
            let state = entry.state;
            assert!(
                state.has_color_chain(),
                "take() only accepts zeroed or free frames"
            );
            assert!(
                !entry.flags.contains(FrameFlags::WRITE_IN_PROGRESS)
                    && !entry.flags.contains(FrameFlags::READ_IN_PROGRESS),
                "cannot take a frame with I/O in progress"
            );
            assert!(self.list(state).total != 0, "taking from an empty list");
            state
        };

        self.stitch_around(frame, state);

        // Color chain removal. The head case is O(1); otherwise walk the chain to find the parent
        // (bounded by the table length).
        let color = self.color_of(frame);
        let next_color = self.entry(frame).next_color.get();
        let bucket_head = self.buckets.inner[Self::color_table(state)][color].head;
        if bucket_head == Some(frame) {
            let bucket = &mut self.buckets.inner[Self::color_table(state)][color];
            bucket.head = next_color;
            if next_color.is_none() {
                bucket.tail = None;
            }
        } else {
            let mut parent = match bucket_head {
                Some(p) => p,
                None => panic!("frame is not on its color chain"),
            };
            let mut steps = 0usize;
            loop {
                let child = self.entry(parent).next_color.get();
                if child == Some(frame) {
                    self.entry_mut(parent).next_color = Link::from(next_color);
                    if next_color.is_none() {
                        self.buckets.inner[Self::color_table(state)][color].tail = Some(parent);
                    }
                    break;
                }
                parent = match child {
                    Some(c) => c,
                    None => panic!("frame is not on its color chain"),
                };
                steps += 1;
                if steps > self.frames.len() {
                    panic!("color chain does not terminate");
                }
            }
        }

        self.entry_mut(frame).next_color = Link::NONE;
        self.entry_mut(frame).state = FrameState::Active;
        self.removal_accounting(state, frame, false);
    }

    /// Allocation-path removal of a colored frame known to be the head of its color chain. Clears
    /// flags and applies removal accounting.
    pub(super) fn pop_colored(&mut self, frame: Pfn) {
        let state = self.entry(frame).state;
        assert!(
            !self
                .entry(frame)
                .flags
                .contains(FrameFlags::REMOVAL_REQUESTED),
            "allocating a frame flagged for removal"
        );

        let color = self.color_of(frame);
        let next_color = self.entry(frame).next_color.get();
        {
            let bucket = &mut self.buckets.inner[Self::color_table(state)][color];
            assert_eq!(
                bucket.head,
                Some(frame),
                "color chain head must be the frame being allocated"
            );
            bucket.head = next_color;
            if next_color.is_none() {
                bucket.tail = None;
            }
        }

        self.stitch_around(frame, state);
        self.removal_accounting(state, frame, false);
        let entry = self.entry_mut(frame);
        entry.state = FrameState::Active;
        entry.flags = FrameFlags::empty();
        entry.set_prototype(None);
        entry.next_color = Link::NONE;
    }
}

#[cfg(test)]
mod tests {
    use FrameState::*;

    use super::super::testkit::*;
    use super::super::*;
    use super::*;

    #[test]
    fn pop_clears_flags_and_keeps_bookkeeping() {
        let mut db = new_db();
        release_all(&mut db, Free, &[3, 9, 5]);
        db.entry_mut(Pfn::new(3)).flags.insert(FrameFlags::MODIFIED);
        assert_eq!(db.pop(Free), Pfn::new(3));
        assert_eq!(db.entry(Pfn::new(3)).state, Active);
        assert!(db.entry(Pfn::new(3)).flags.is_empty());
        assert_eq!(u32::from(db.entry(Pfn::new(3)).color), PRIMARY_COLOR);
        assert_eq!(db.list_total(Free), 2);
        assert_eq!(db.free.head, Some(Pfn::new(9)));
        assert_eq!(db.entry(Pfn::new(9)).prev, None);
        assert_eq!(db.available(), 2);
        // Frame 3 is color 3 (sole); 9 and 5 are color 1.
        assert_eq!(db.buckets.inner[1][3].head, None);
        assert_eq!(db.buckets.inner[1][3].tail, None);
        assert_eq!(db.buckets.inner[1][1].head, Some(Pfn::new(9)));
        assert_eq!(db.buckets.inner[1][1].tail, Some(Pfn::new(5)));
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    #[should_panic(expected = "pop from an empty list")]
    fn pop_from_empty_list_panics() {
        let mut db = new_db();
        db.pop(Free);
    }

    #[test]
    #[should_panic(expected = "modified list")]
    fn pop_from_modified_list_panics() {
        let mut db = new_db();
        db.release(Pfn::new(4), Modified);
        db.pop(Modified);
    }

    #[test]
    fn unlink_middle_stitches_neighbors() {
        let mut db = new_db();
        release_all(&mut db, Standby, &[10, 14, 18]);
        assert_eq!(db.unlink(Pfn::new(14)), UnlinkOutcome::Unlinked);
        assert_eq!(db.list_total(Standby), 2);
        assert_eq!(db.entry(Pfn::new(10)).next, Some(Pfn::new(18)));
        assert_eq!(db.entry(Pfn::new(18)).prev, Some(Pfn::new(10)));
        assert_eq!(db.entry(Pfn::new(14)).next, None);
        assert_eq!(db.entry(Pfn::new(14)).prev, None);
        assert_eq!(db.entry(Pfn::new(14)).state, Active);
        assert_eq!(db.available(), 2);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn unlink_head_tail_and_sole_frames() {
        let mut db = new_db();
        release_all(&mut db, Standby, &[10, 14, 18]);
        db.unlink(Pfn::new(10));
        assert_eq!(db.standby.head, Some(Pfn::new(14)));
        assert_eq!(db.entry(Pfn::new(14)).prev, None);
        db.unlink(Pfn::new(18));
        assert_eq!(db.standby.tail, Some(Pfn::new(14)));
        assert_eq!(db.entry(Pfn::new(14)).next, None);
        db.unlink(Pfn::new(14));
        assert_eq!(db.standby.head, None);
        assert_eq!(db.standby.tail, None);
        assert_eq!(db.list_total(Standby), 0);
        assert_eq!(db.available(), 0);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn unlink_busy_frame_is_left_in_place() {
        let mut db = new_db();
        db.release(Pfn::new(10), Standby);
        db.entry_mut(Pfn::new(10)).refcount = 1;
        assert_eq!(db.unlink(Pfn::new(10)), UnlinkOutcome::Busy);
        assert_eq!(db.list_total(Standby), 1);
        assert_eq!(db.entry(Pfn::new(10)).state, Standby);
    }

    #[test]
    #[should_panic(expected = "corrupts the list")]
    fn unlink_referenced_mapped_frame_panics() {
        let mut db = new_db();
        db.release(Pfn::new(10), Standby);
        db.entry_mut(Pfn::new(10)).refcount = 1;
        db.entry_mut(Pfn::new(10)).share_count = 1;
        db.unlink(Pfn::new(10));
    }

    #[test]
    #[should_panic(expected = "take()")]
    fn unlink_free_frame_requires_take() {
        let mut db = new_db();
        db.release(Pfn::new(4), Free);
        db.unlink(Pfn::new(4));
    }

    #[test]
    fn take_specific_colored_frame_keeps_chains_consistent() {
        let mut db = new_db();
        // Colors (mask 3): 4 and 8 are color 0; 5, 9, 13, 17 are color 1.
        release_all(&mut db, Free, &[4, 5, 9, 8, 13, 17]);
        db.entry_mut(Pfn::new(9)).flags.insert(FrameFlags::MODIFIED);

        db.take(Pfn::new(9));
        assert_eq!(db.entry(Pfn::new(5)).next, Some(Pfn::new(8)));
        assert_eq!(db.entry(Pfn::new(8)).prev, Some(Pfn::new(5)));
        assert_eq!(db.entry(Pfn::new(9)).state, Active);
        // Flags survive take: the caller owns the rest of the transition.
        assert!(db.entry(Pfn::new(9)).flags.contains(FrameFlags::MODIFIED));
        assert_eq!(db.entry(Pfn::new(5)).next_color, Some(Pfn::new(13)));
        assert_eq!(db.buckets.inner[1][1].tail, Some(Pfn::new(17)));
        assert_eq!(db.list_total(Free), 5);
        assert_eq!(db.available(), 5);
        assert_eq!(db.audit(), Ok(()));

        // Tail of a color chain keeps the bucket tail correct.
        db.take(Pfn::new(17));
        assert_eq!(db.buckets.inner[1][1].tail, Some(Pfn::new(13)));
        assert_eq!(db.entry(Pfn::new(13)).next_color, None);
        // Head of a color chain.
        db.take(Pfn::new(5));
        assert_eq!(db.buckets.inner[1][1].head, Some(Pfn::new(13)));
        // A chain with more than one frame left.
        db.take(Pfn::new(4));
        assert_eq!(db.buckets.inner[1][0].head, Some(Pfn::new(8)));
        // Sole frame of a color chain empties the bucket.
        db.take(Pfn::new(8));
        assert_eq!(db.buckets.inner[1][0].head, None);
        assert_eq!(db.buckets.inner[1][0].tail, None);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    #[should_panic(expected = "take() only accepts")]
    fn take_requires_a_colored_state() {
        let mut db = new_db();
        db.release(Pfn::new(10), Standby);
        db.take(Pfn::new(10));
    }
}
