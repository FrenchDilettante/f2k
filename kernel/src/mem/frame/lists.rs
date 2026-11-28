//! The per-state lists and the per-color chains of the colored ones: their heads, the links'
//! upkeep, and the counters every insertion and removal keeps.

use super::super::phys::Pfn;
use super::{FrameDb, FrameEntry, FrameFlags, FrameHooks, FrameState, Link, MAX_COLOR_COUNT};

/// Head of one frame list: length plus first/last frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct FrameList {
    pub(super) total: u32,
    pub(super) head: Option<Pfn>,
    pub(super) tail: Option<Pfn>,
}

/// Head and tail of one per-color chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct ColorBucket {
    pub(super) head: Option<Pfn>,
    pub(super) tail: Option<Pfn>,
}

/// The per-color chain heads for the two colored states. Kept outside [`FrameDb`] so the database
/// itself stays small: boot code holds it by value without a multi-kilobyte stack frame.
#[derive(Debug)]
pub struct ColorTables {
    pub(super) inner: [[ColorBucket; MAX_COLOR_COUNT]; 2],
}

impl ColorTables {
    /// Empty tables (const, so large instances live in BSS).
    pub const fn new() -> Self {
        ColorTables {
            inner: [[ColorBucket {
                head: None,
                tail: None,
            }; MAX_COLOR_COUNT]; 2],
        }
    }
}

impl<H: FrameHooks> FrameDb<H> {
    pub(super) fn entry_mut(&mut self, frame: Pfn) -> &mut FrameEntry {
        assert!(
            frame != Pfn::ZERO && frame.index() < self.frames.len(),
            "invalid frame id {:#x}",
            frame
        );
        &mut self.frames[frame.index()]
    }

    pub(super) fn list(&self, state: FrameState) -> &FrameList {
        match state {
            FrameState::Zeroed => &self.zeroed,
            FrameState::Free => &self.free,
            FrameState::Standby => &self.standby,
            FrameState::Modified => &self.modified,
            FrameState::ModifiedNoWrite => &self.modified_no_write,
            FrameState::Bad => &self.bad,
            state => panic!("state {:?} has no frame list", state),
        }
    }

    pub(super) fn list_mut(&mut self, state: FrameState) -> &mut FrameList {
        match state {
            FrameState::Zeroed => &mut self.zeroed,
            FrameState::Free => &mut self.free,
            FrameState::Standby => &mut self.standby,
            FrameState::Modified => &mut self.modified,
            FrameState::ModifiedNoWrite => &mut self.modified_no_write,
            FrameState::Bad => &mut self.bad,
            state => panic!("state {:?} has no frame list", state),
        }
    }

    /// Color chain table index for a colored state.
    pub(super) fn color_table(state: FrameState) -> usize {
        match state {
            FrameState::Zeroed => 0,
            FrameState::Free => 1,
            state => panic!("state {:?} has no color chains", state),
        }
    }

    /// Color of a frame: its position in the color chains, derived from the frame number.
    pub(super) fn color_of(&self, frame: Pfn) -> usize {
        (frame.get() & self.color_mask) as usize
    }

    /// The transition tallies: the shared/private split, in lockstep with the transition lists.
    pub(super) fn tally_add(&mut self, frame: Pfn) {
        if self.entry(frame).flags.contains(FrameFlags::PROTOTYPE_PTE) {
            self.transition_shared += 1;
        } else {
            self.transition_private += 1;
        }
        self.assert_tallies();
    }

    pub(super) fn tally_remove(&mut self, frame: Pfn) {
        if self.entry(frame).flags.contains(FrameFlags::PROTOTYPE_PTE) {
            self.transition_shared -= 1;
        } else {
            self.transition_private -= 1;
        }
        self.assert_tallies();
    }

    pub(super) fn assert_tallies(&self) {
        let transition_total =
            self.standby.total + self.modified.total + self.modified_no_write.total;
        assert!(
            self.transition_private + self.transition_shared == transition_total,
            "transition tallies disagree with the transition lists"
        );
    }

    /// Append `frame` at the tail of `state`'s list.
    pub(super) fn append_to_list(&mut self, frame: Pfn, state: FrameState) {
        let old_tail = {
            let list = self.list_mut(state);
            list.total += 1;
            let old = list.tail;
            list.tail = Some(frame);
            if old.is_none() {
                list.head = Some(frame);
            }
            old
        };
        if let Some(tail) = old_tail {
            self.entry_mut(tail).next = Link::from(Some(frame));
        }
        let entry = self.entry_mut(frame);
        entry.prev = Link::from(old_tail);
        entry.next = Link::NONE;
    }

    /// Append `frame` at the tail of its color chain.
    pub(super) fn append_to_color_chain(&mut self, frame: Pfn, state: FrameState) {
        let color = self.color_of(frame);
        let old_tail = {
            let bucket = &mut self.buckets.inner[Self::color_table(state)][color];
            let old = bucket.tail;
            bucket.tail = Some(frame);
            if old.is_none() {
                bucket.head = Some(frame);
            }
            old
        };
        if let Some(tail) = old_tail {
            self.entry_mut(tail).next_color = Link::from(Some(frame));
        }
        self.entry_mut(frame).next_color = Link::NONE;
    }

    /// Stitch the main chain around `frame` (already known to be on `state`'s list), decrement the
    /// total, and clear its links.
    pub(super) fn stitch_around(&mut self, frame: Pfn, state: FrameState) {
        let next = self.entry(frame).next.get();
        let prev = self.entry(frame).prev.get();
        if let Some(n) = next {
            self.entry_mut(n).prev = Link::from(prev);
        } else {
            self.list_mut(state).tail = prev;
        }
        if let Some(p) = prev {
            self.entry_mut(p).next = Link::from(next);
        } else {
            self.list_mut(state).head = next;
        }
        self.list_mut(state).total -= 1;
        let entry = self.entry_mut(frame);
        entry.next = Link::NONE;
        entry.prev = Link::NONE;
    }

    /// Removal-side accounting shared by every removal path: available count, transition tallies
    /// (reading flags while they are still intact), the standby restore hook, and the low-frames
    /// hook.
    pub(super) fn removal_accounting(
        &mut self,
        state: FrameState,
        frame: Pfn,
        restore_on_standby: bool,
    ) {
        if state.counts_as_available() {
            self.available -= 1;
            if state == FrameState::Standby {
                self.tally_remove(frame);
                if restore_on_standby {
                    self.hooks.restore_transition(frame);
                }
            }
            if self.available < self.min_free {
                self.hooks.reclaim_frames();
            }
        } else if state.is_transition() {
            self.tally_remove(frame);
        }
    }
}
