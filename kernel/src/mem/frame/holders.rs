//! A frame's holders beyond its first (views of a section, a transition entry naming a standby
//! frame), and an image segment's back-link to the frames it names (NT's prototype PTEs).

use super::super::phys::Pfn;
use super::{FrameDb, FrameFlags, FrameHooks, FrameState, Prototype, UnlinkOutcome};

impl<H: FrameHooks> FrameDb<H> {
    /// Count one more holder of a frame: a view mapping a section's frame besides the section, or
    /// a transition entry naming a standby frame — the hold that keeps the allocator from handing
    /// the frame out while the entry names it. A frame starts with one holder, whoever allocated
    /// it.
    pub fn share(&mut self, frame: Pfn) {
        let entry = self.entry_mut(frame);
        assert!(
            matches!(entry.state, FrameState::Active | FrameState::Standby),
            "sharing a frame that is neither in use nor on standby"
        );
        entry.share_count += 1;
    }

    /// Drop one holder of a frame: true when it was the last, the caller then releasing it. A
    /// standby frame's holder is the transition entry naming it, dropped when the entry is
    /// re-faulted or dropped.
    pub fn unshare(&mut self, frame: Pfn) -> bool {
        let entry = self.entry_mut(frame);
        assert!(
            matches!(entry.state, FrameState::Active | FrameState::Standby),
            "unsharing a frame that is neither in use nor on standby"
        );
        if entry.share_count == 0 {
            return true;
        }
        entry.share_count -= 1;
        false
    }

    /// Mark an in-use frame as slot `prototype` of an image segment's frame table names it (the
    /// segment's frames are linked as they are made).
    pub fn link_prototype(&mut self, frame: Pfn, prototype: Prototype) {
        let entry = self.entry_mut(frame);
        assert_eq!(
            entry.state,
            FrameState::Active,
            "linking a frame not in use"
        );
        entry.flags.insert(FrameFlags::PROTOTYPE_PTE);
        entry.set_prototype(Some(prototype));
    }

    /// Whether the frame is still the one slot `prototype` names: linked to it, and in use or on
    /// Standby (a frame handed out again, or gone to another list, has lost its link).
    pub fn is_prototype(&self, frame: Pfn, prototype: Prototype) -> bool {
        let entry = self.entry(frame);
        matches!(entry.state, FrameState::Active | FrameState::Standby)
            && entry.flags.contains(FrameFlags::PROTOTYPE_PTE)
            && entry.prototype() == Some(prototype)
    }

    /// An image segment's last reference went: it drops its hold on its frame for the cache. With
    /// no other holder the frame goes to Standby, its back-link kept (true): the allocator may hand
    /// it out — the link then goes — or the segment take it back ([`Self::reclaim_prototype`]).
    /// With another holder the frame stays with it, the segment's hold dropped (false).
    pub fn park_prototype(&mut self, frame: Pfn) -> bool {
        if !self.unshare(frame) {
            return false;
        }
        self.release(frame, FrameState::Standby);
        true
    }

    /// A parked image segment takes back the frame slot `prototype` named: true when it still is
    /// that slot's, in use again (off Standby when it waited there: a soft fault, no read); false
    /// when the allocator handed it out meanwhile.
    pub fn reclaim_prototype(&mut self, frame: Pfn, prototype: Prototype) -> bool {
        if !self.is_prototype(frame, prototype) {
            return false;
        }
        if self.entry(frame).state == FrameState::Standby {
            let unlinked = self.unlink(frame);
            assert_eq!(
                unlinked,
                UnlinkOutcome::Unlinked,
                "a parked frame has no I/O"
            );
        }
        true
    }

    /// Drop the frame's back-link (it stops being an image segment's).
    pub(super) fn unlink_prototype(&mut self, frame: Pfn) {
        let entry = self.entry_mut(frame);
        entry.flags.remove(FrameFlags::PROTOTYPE_PTE);
        entry.set_prototype(None);
    }
}

#[cfg(test)]
mod tests {
    use FrameState::*;

    use super::super::testkit::*;
    use super::super::*;
    use super::*;

    /// An image segment's frame keeps its back-link in use and parked on Standby — counted as a
    /// shared transition frame there — and loses it once handed out again or given back to any
    /// other list, so its old slot can tell it is no longer its own.
    #[test]
    fn a_prototype_link_lives_while_the_frame_is_the_segments() {
        let mut db = new_db();
        release_all(&mut db, Free, &[3, 4]);
        let slot = Prototype::new(Pfn::new(9), 5);
        let frame = db.allocate(PRIMARY_COLOR);
        db.link_prototype(frame, slot);
        assert!(db.is_prototype(frame, slot));
        assert!(
            !db.is_prototype(frame, Prototype::new(Pfn::new(9), 6)),
            "another slot"
        );

        // Parked: on Standby, still linked; a holder left keeps it in use instead.
        db.share(frame);
        assert!(!db.park_prototype(frame), "a view still holds it");
        assert_eq!(db.entry(frame).state, Active);
        assert!(db.park_prototype(frame));
        assert_eq!(db.entry(frame).state, Standby);
        assert!(db.is_prototype(frame, slot));
        assert_eq!((db.transition_shared, db.transition_private), (1, 0));
        // Revived: in use again, still linked.
        assert!(db.reclaim_prototype(frame, slot));
        assert_eq!(db.entry(frame).state, Active);
        assert!(db.is_prototype(frame, slot));
        assert_eq!(db.transition_shared, 0);

        // Parked again, then handed out: the link goes.
        assert!(db.park_prototype(frame));
        let other = db.allocate(PRIMARY_COLOR);
        assert_ne!(other, frame, "Free comes before Standby");
        assert_eq!(db.allocate(PRIMARY_COLOR), frame, "then the parked frame");
        assert!(!db.is_prototype(frame, slot));
        assert!(!db.reclaim_prototype(frame, slot));
        assert_eq!(db.entry(frame).state, Active, "left to its new user");

        // Linked, then freed: the link goes with it.
        db.link_prototype(other, slot);
        db.release(other, Free);
        assert!(!db.is_prototype(other, slot));
        assert_eq!(db.entry(other).prototype(), None);
        assert!(db.audit().is_ok());
    }

    /// A frame's holders: each share adds one, each unshare drops one, and the last unshare says so
    /// (the frame is then the caller's to release); releasing a frame still shared is refused.
    #[test]
    fn holders_count_down_to_the_last() {
        let mut db = new_db();
        release_all(&mut db, Free, &[3]);
        let frame = db.allocate(PRIMARY_COLOR);
        db.share(frame);
        db.share(frame);
        assert!(!db.unshare(frame));
        assert!(!db.unshare(frame));
        assert!(db.unshare(frame), "the last holder");
        db.release(frame, Free);
        assert_eq!(db.audit(), Ok(()));
    }

    #[test]
    #[should_panic(expected = "other holders still map")]
    fn releasing_a_shared_frame_is_refused() {
        let mut db = new_db();
        release_all(&mut db, Free, &[3]);
        let frame = db.allocate(PRIMARY_COLOR);
        db.share(frame);
        db.release(frame, Free);
    }

    /// The Transition re-fault's sequence: the held standby frame is unlinked and its hold
    /// dropped — the frame is back in use with no extra holders, the caller mapping it present.
    #[test]
    fn a_refaulted_transition_frame_is_unlinked_and_unshared() {
        let mut db = new_db();
        release_all(&mut db, Standby, &[10, 14]);
        db.share(Pfn::new(10));
        assert_eq!(db.unlink(Pfn::new(10)), UnlinkOutcome::Unlinked);
        assert_eq!(db.entry(Pfn::new(10)).state, Active);
        assert!(!db.unshare(Pfn::new(10)), "the hold was the only one");
        assert_eq!(db.entry(Pfn::new(10)).share_count, 0);
        assert_eq!(db.list_total(Standby), 1);
        assert_eq!(db.available(), 1);
        // Back to one holder: the caller may release it as it would any in-use frame.
        db.release(Pfn::new(10), Free);
        assert_eq!(db.audit(), Ok(()));
    }

    /// Unsharing a standby frame directly (its entry dropped without a re-fault) leaves it on the
    /// list, now allocatable again; sharing a frame on a colored list is refused.
    #[test]
    fn unsharing_a_standby_frame_frees_it_for_allocation() {
        let mut db = new_db();
        release_all(&mut db, Standby, &[10]);
        db.share(Pfn::new(10));
        assert!(!db.unshare(Pfn::new(10)));
        assert_eq!(db.entry(Pfn::new(10)).state, Standby);
        assert_eq!(db.try_allocate(PRIMARY_COLOR), Some(Pfn::new(10)));
    }

    #[test]
    #[should_panic(expected = "neither in use nor on standby")]
    fn sharing_a_free_frame_is_refused() {
        let mut db = new_db();
        release_all(&mut db, Free, &[4]);
        db.share(Pfn::new(4));
    }

    #[test]
    #[should_panic(expected = "neither in use nor on standby")]
    fn unsharing_a_modified_frame_is_refused() {
        let mut db = new_db();
        release_all(&mut db, Modified, &[4]);
        db.unshare(Pfn::new(4));
    }
}
