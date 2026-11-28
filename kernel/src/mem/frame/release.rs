//! Releasing frames onto the lists: one at a time, or a run of unused ones in one pass.

use core::ops::Range;

use super::super::phys::{self, Pfn, PhysWord};
use super::{FrameDb, FrameEntry, FrameFlags, FrameHooks, FrameState, Link, PRIMARY_COLOR};

impl<H: FrameHooks> FrameDb<H> {
    /// Release `frame` onto the list for `state`, appending at the tail.
    ///
    /// The frame must be off-list with no references. If the frame is flagged
    /// [`FrameFlags::REMOVAL_REQUESTED`] and the target is an available state, the frame is
    /// diverted to the Bad list instead.
    pub fn release(&mut self, frame: Pfn, state: FrameState) {
        {
            let entry = self.entry(frame);
            assert_eq!(
                entry.refcount, 0,
                "releasing a frame with outstanding references"
            );
            assert_eq!(
                entry.share_count, 0,
                "releasing a frame other holders still map"
            );
            assert!(!entry.state.is_list_state(), "frame is already on a list");
        }

        // Only Standby keeps an image segment's frame for its revival: any other list takes the
        // frame from its segment.
        if state != FrameState::Standby {
            self.unlink_prototype(frame);
        }
        let mut target = state;
        if state.counts_as_available()
            && self
                .entry(frame)
                .flags
                .contains(FrameFlags::REMOVAL_REQUESTED)
        {
            if state == FrameState::Standby {
                self.hooks.restore_transition(frame);
            }
            target = FrameState::Bad;
        }

        self.append_to_list(frame, target);
        self.entry_mut(frame).state = target;

        if target.counts_as_available() {
            self.available += 1;
            if self.available == self.low_water {
                self.hooks.available_low();
            } else if self.available == self.high_water {
                self.hooks.available_high();
            }

            if target.has_color_chain() {
                {
                    let entry = self.entry(frame);
                    assert!(
                        !entry.flags.contains(FrameFlags::IN_PAGE_ERROR),
                        "an in-page-error frame cannot join a colored list"
                    );
                    assert_eq!(
                        u32::from(entry.color),
                        PRIMARY_COLOR,
                        "frames have a single primary color"
                    );
                }
                self.append_to_color_chain(frame, target);
                if target == FrameState::Zeroed {
                    self.hooks.stamp_zeroed(frame);
                }
            } else {
                self.tally_add(frame); // Standby
            }

            if target == FrameState::Free
                && !self.zeroing_armed
                && self.free.total >= self.zero_threshold
            {
                self.zeroing_armed = true;
                self.hooks.zeroing_needed();
            }
        } else if target.is_transition() {
            self.tally_add(frame); // Modified, ModifiedNoWrite
        }
    }

    /// Release the frames of `run` onto the colored list for `state` (Free or Zeroed), with the
    /// result of releasing each in ascending order: the same list and color-chain order, counters
    /// and hooks. Every frame of the run is unused, as a fresh entry is ([`FrameEntry::new`]):
    /// checked over the run before one pass links it.
    pub fn release_run(&mut self, run: Range<Pfn>, state: FrameState) {
        assert!(
            state.has_color_chain(),
            "a run is released onto a colored list"
        );
        if run.is_empty() {
            return;
        }
        assert!(
            run.start != Pfn::ZERO && run.end.index() <= self.frames.len(),
            "invalid frame run {:#x}..{:#x}",
            run.start,
            run.end
        );
        let (first, last) = (run.start, run.end - 1);
        let count = run.end - run.start;
        let colors = self.colors as PhysWord;
        let old_tail = self.list(state).tail;
        let entries = &mut self.frames[run.start.index()..run.end.index()];
        assert!(
            entries.iter().all(|entry| *entry == FrameEntry::new()),
            "a released run holds a frame in use or on a list"
        );

        // The list: the run follows the old tail in frame order.
        for (frame, entry) in phys::frames(run.clone()).zip(entries.iter_mut()) {
            entry.state = state;
            entry.prev = Link::from(if frame == first {
                old_tail
            } else {
                Some(frame - 1)
            });
            entry.next = Link::from((frame != last).then_some(frame + 1));
            entry.next_color = Link::from(Some(frame + colors).filter(|&next| next <= last));
        }
        if let Some(tail) = old_tail {
            self.entry_mut(tail).next = Link::from(Some(first));
        }
        let list = self.list_mut(state);
        list.head.get_or_insert(first);
        list.tail = Some(last);
        list.total += count;

        // The color chains: each color's first frame of the run follows its chain's old tail, its
        // last ends the chain.
        let table = Self::color_table(state);
        for head in phys::frames(first..first + count.min(colors)) {
            let color = self.color_of(head);
            let tail = head + (last - head) / colors * colors;
            let bucket = &mut self.buckets.inner[table][color];
            let old = bucket.tail.replace(tail);
            bucket.head.get_or_insert(head);
            if let Some(old) = old {
                self.entry_mut(old).next_color = Link::from(Some(head));
            }
        }

        // Accounting and hooks, as the releases one at a time fire them.
        let before = self.available;
        self.available += count;
        let after = self.available;
        let reached = |mark: u32| before < mark && mark <= after;
        let (low, high) = (self.low_water, self.high_water);
        if reached(low) {
            self.hooks.available_low();
        }
        if reached(high) && high != low {
            self.hooks.available_high();
        }
        if state == FrameState::Zeroed {
            for frame in phys::frames(run) {
                self.hooks.stamp_zeroed(frame);
            }
        } else if !self.zeroing_armed && self.free.total >= self.zero_threshold {
            self.zeroing_armed = true;
            self.hooks.zeroing_needed();
        }
    }
}

#[cfg(test)]
mod tests {
    use FrameState::*;

    use super::super::testkit::*;
    use super::super::*;
    use super::*;

    /// Everything a database holds: entries, lists, color chains, counters, latches and hooks.
    fn assert_same<H: FrameHooks + PartialEq + core::fmt::Debug>(a: &FrameDb<H>, b: &FrameDb<H>) {
        assert_eq!(a.frames, b.frames);
        for state in [Zeroed, Free, Standby, Modified, ModifiedNoWrite, Bad] {
            assert_eq!(a.list(state), b.list(state), "{state:?} list");
        }
        assert_eq!(
            a.buckets.inner[0][..a.colors],
            b.buckets.inner[0][..b.colors]
        );
        assert_eq!(
            a.buckets.inner[1][..a.colors],
            b.buckets.inner[1][..b.colors]
        );
        assert_eq!(
            (
                a.available,
                a.zeroing_armed,
                a.transition_private,
                a.transition_shared
            ),
            (
                b.available,
                b.zeroing_armed,
                b.transition_private,
                b.transition_shared
            )
        );
        assert_eq!(a.hooks, b.hooks);
    }

    /// A run released at once leaves the database exactly as releasing its frames one at a time in
    /// ascending order does: list order, every color chain, counters and hooks, whatever the color
    /// count, the target list, the runs' lengths against the color count, and the frames already
    /// listed before and between them.
    #[test]
    fn release_run_matches_releasing_each_frame() {
        let runs: [Range<Pfn>; 7] = [
            Pfn::new(1)..Pfn::new(2),
            Pfn::new(3)..Pfn::new(3),
            Pfn::new(4)..Pfn::new(7),
            Pfn::new(9)..Pfn::new(24),
            Pfn::new(26)..Pfn::new(29),
            Pfn::new(30)..Pfn::new(31),
            Pfn::new(33)..Pfn::new(TABLE as u32),
        ];
        for colors in [2, 4, 8, 16] {
            for state in [Free, Zeroed] {
                let (mut each, mut at_once) = (db_with_colors(colors), db_with_colors(colors));
                for db in [&mut each, &mut at_once] {
                    db.set_zeroing_threshold(20);
                    db.release(Pfn::new(8), Free);
                    db.release(Pfn::new(25), Zeroed);
                    db.release(Pfn::new(2), Standby);
                }
                for (index, run) in runs.iter().enumerate() {
                    for frame in phys::frames(run.clone()) {
                        each.release(frame, state);
                    }
                    at_once.release_run(run.clone(), state);
                    // Single releases between runs, onto either colored list.
                    if index == 3 {
                        each.release(Pfn::new(32), Free);
                        at_once.release(Pfn::new(32), Free);
                    }
                    assert_same(&each, &at_once);
                }
                assert_eq!(at_once.audit(), Ok(()));
                // And the lists hand the frames out in the same order.
                while each.available() > 0 {
                    let color = each.available() % colors as u32;
                    assert_eq!(each.allocate(color), at_once.allocate(color));
                }
                assert_same(&each, &at_once);
            }
        }
    }

    /// A run holding a listed frame is refused before anything is linked.
    #[test]
    #[should_panic(expected = "a released run holds a frame in use or on a list")]
    fn release_run_refuses_a_listed_frame() {
        let mut db = new_db();
        db.release(Pfn::new(5), Free);
        db.release_run(Pfn::new(3)..Pfn::new(8), Free);
    }

    /// Runs go onto the colored lists only.
    #[test]
    #[should_panic(expected = "a run is released onto a colored list")]
    fn release_run_requires_a_colored_state() {
        new_db().release_run(Pfn::new(3)..Pfn::new(8), Standby);
    }

    /// A run past the table is refused.
    #[test]
    #[should_panic(expected = "invalid frame run")]
    fn release_run_refuses_frames_out_of_range() {
        new_db().release_run(Pfn::new(60)..Pfn::new(TABLE as u32 + 1), Free);
    }

    #[test]
    fn available_counts_only_allocatable_lists() {
        let mut db = new_db();
        release_all(&mut db, Zeroed, &[1]);
        release_all(&mut db, Free, &[2, 3]);
        release_all(&mut db, Standby, &[4, 5, 6]);
        assert_eq!(db.available(), 6);
        release_all(&mut db, Modified, &[7]);
        release_all(&mut db, ModifiedNoWrite, &[8]);
        release_all(&mut db, Bad, &[9]);
        assert_eq!(db.available(), 6);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn release_appends_in_fifo_order() {
        let mut db = new_db();
        release_all(&mut db, Free, &[3, 9, 5]);
        assert_eq!(db.free.head, Some(Pfn::new(3)));
        assert_eq!(db.free.tail, Some(Pfn::new(5)));
        assert_eq!(db.entry(Pfn::new(3)).prev, None);
        assert_eq!(db.entry(Pfn::new(9)).prev, Some(Pfn::new(3)));
        assert_eq!(db.entry(Pfn::new(9)).next, Some(Pfn::new(5)));
        assert_eq!(db.entry(Pfn::new(5)).next, None);
        assert_eq!(db.pop(Free), Pfn::new(3));
        assert_eq!(db.pop(Free), Pfn::new(9));
        assert_eq!(db.pop(Free), Pfn::new(5));
        assert_eq!(db.list_total(Free), 0);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn release_into_zeroed_stamps() {
        let mut db = new_db();
        db.release(Pfn::new(7), Zeroed);
        assert_eq!(db.hooks.stamped, pfns(&[7]));
        db.release(Pfn::new(8), Free);
        assert_eq!(db.hooks.stamped, pfns(&[7]));
        assert!(db.hooks.zeroed.is_empty());
    }

    #[test]
    fn release_into_bad_has_no_side_effects() {
        let mut db = new_db();
        db.release(Pfn::new(10), Bad);
        assert_eq!(db.available(), 0);
        assert_eq!(db.entry(Pfn::new(10)).state, Bad);
        assert_eq!(db.list_total(Bad), 1);
        assert_eq!(db.buckets.inner[0][10 & 3].head, None);
        assert_eq!(db.buckets.inner[1][10 & 3].head, None);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    fn removal_requested_frames_divert_to_bad() {
        let mut db = new_db();
        db.entry_mut(Pfn::new(4))
            .flags
            .insert(FrameFlags::REMOVAL_REQUESTED);
        db.release(Pfn::new(4), Free);
        assert_eq!(db.entry(Pfn::new(4)).state, Bad);
        assert_eq!(db.list_total(Free), 0);
        assert_eq!(db.list_total(Bad), 1);
        assert_eq!(db.available(), 0);

        db.entry_mut(Pfn::new(5))
            .flags
            .insert(FrameFlags::REMOVAL_REQUESTED);
        db.release(Pfn::new(5), Standby);
        assert_eq!(db.entry(Pfn::new(5)).state, Bad);
        assert_eq!(db.list_total(Bad), 2);
        assert_eq!(db.available(), 0);
        assert_eq!(db.hooks.restored, pfns(&[5]));
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    #[should_panic(expected = "already on a list")]
    fn double_release_panics() {
        let mut db = new_db();
        db.release(Pfn::new(4), Free);
        db.release(Pfn::new(4), Free);
    }

    #[test]
    #[should_panic(expected = "outstanding references")]
    fn release_with_references_panics() {
        let mut db = new_db();
        db.entry_mut(Pfn::new(4)).refcount = 1;
        db.release(Pfn::new(4), Free);
    }

    #[test]
    fn zeroing_is_requested_once_per_pass_and_only_for_free() {
        let mut db = new_db();
        db.set_zeroing_threshold(3);
        release_all(&mut db, Free, &[1, 2, 3]);
        assert_eq!(db.hooks.zeroing, 1);
        db.release(Pfn::new(4), Free); // Pass already armed: no second request.
        assert_eq!(db.hooks.zeroing, 1);
        db.zeroing_done();
        db.release(Pfn::new(5), Free); // Armed again at the next release.
        assert_eq!(db.hooks.zeroing, 2);

        // Releasing into the zeroed list never requests a pass.
        {
            let mut db = new_db();
            db.set_zeroing_threshold(3);
            release_all(&mut db, Zeroed, &[1, 2, 3]);
            assert_eq!(db.hooks.zeroing, 0);
        }
    }

    #[test]
    fn available_water_marks_fire_on_release_only() {
        let mut db = new_db();
        release_all(&mut db, Free, &[1, 2]);
        assert_eq!(db.hooks.low, 1);
        db.take(Pfn::new(1)); // Removal path: no event.
        assert_eq!(db.hooks.low, 1);
        db.release(Pfn::new(3), Free); // Back at the low mark: fires again.
        assert_eq!(db.hooks.low, 2);
        for f in 4..=20u32 {
            db.release(Pfn::new(f), Free);
        }
        assert_eq!(db.available(), 19);
        assert_eq!(db.hooks.high, 1);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    #[should_panic(expected = "in-page-error")]
    fn release_rejects_in_page_error_frames_on_colored_lists() {
        let mut db = new_db();
        db.entry_mut(Pfn::new(4))
            .flags
            .insert(FrameFlags::IN_PAGE_ERROR);
        db.release(Pfn::new(4), Free);
    }
}
