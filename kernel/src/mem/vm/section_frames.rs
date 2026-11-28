//! A section's frames, named page by page in frame tables, and an image segment's cached on
//! Standby.

use super::{Pages, VmError, SECTION_TABLES, TABLE_SLOTS};
use crate::mem::phys::PhysAddr;

/// A section's frames, page by page: the section is their first holder, each view mapping one a
/// further holder. They are named in frame tables — frames of [`TABLE_SLOTS`] frame addresses each
/// — made as the pages are first needed (an entry or a table not yet made is zero).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SectionFrames {
    tables: [PhysAddr; SECTION_TABLES],
}

impl SectionFrames {
    /// No frames yet.
    pub const fn empty() -> SectionFrames {
        SectionFrames {
            tables: [PhysAddr::ZERO; SECTION_TABLES],
        }
    }

    /// The frame of the section's page `index`, made when it is not yet: a zeroed frame `fill` may
    /// write. ERROR_NOT_ENOUGH_MEMORY past the largest section or without a frame.
    pub fn frame(
        &mut self,
        pages: &mut impl Pages,
        index: u32,
        fill: impl FnOnce(PhysAddr),
    ) -> Result<PhysAddr, VmError> {
        self.make(pages, index, fill, false)
    }

    /// An image segment's [`SectionFrames::frame`]: a frame it makes is linked to its slot, the
    /// back-link its caching keeps ([`SectionFrames::park`]).
    pub fn image_frame(
        &mut self,
        pages: &mut impl Pages,
        index: u32,
        fill: impl FnOnce(PhysAddr),
    ) -> Result<PhysAddr, VmError> {
        self.make(pages, index, fill, true)
    }

    fn make(
        &mut self,
        pages: &mut impl Pages,
        index: u32,
        fill: impl FnOnce(PhysAddr),
        link: bool,
    ) -> Result<PhysAddr, VmError> {
        let (table, slot) = ((index / TABLE_SLOTS) as usize, index % TABLE_SLOTS);
        if table >= SECTION_TABLES {
            return Err(VmError::NoMemory);
        }
        if self.tables[table] == PhysAddr::ZERO {
            self.tables[table] = pages.zeroed_frame().ok_or(VmError::NoMemory)?;
        }
        let existing = PhysAddr::new(pages.frame_word(self.tables[table], slot));
        if existing != PhysAddr::ZERO {
            return Ok(existing);
        }
        let frame = pages.zeroed_frame().ok_or(VmError::NoMemory)?;
        fill(frame);
        pages.set_frame_word(self.tables[table], slot, frame.get());
        if link {
            pages.link_frame(frame, self.tables[table], slot);
        }
        Ok(frame)
    }

    /// The frame of the section's page `index`, when it is made (a file's section reads its page
    /// only when it is not).
    pub fn made(&self, pages: &impl Pages, index: u32) -> Option<PhysAddr> {
        let table = *self.tables.get((index / TABLE_SLOTS) as usize)?;
        (table != PhysAddr::ZERO)
            .then(|| PhysAddr::new(pages.frame_word(table, index % TABLE_SLOTS)))
            .filter(|&frame| frame != PhysAddr::ZERO)
    }

    /// How many frame tables it holds (each a frame of its own).
    pub fn tables_held(&self) -> u32 {
        self.tables
            .iter()
            .filter(|&&table| table != PhysAddr::ZERO)
            .count() as u32
    }

    /// The section is gone: it drops its hold on every frame it made (a frame a view still maps
    /// stays with the view), and gives its tables back.
    pub fn release(&mut self, pages: &mut impl Pages) {
        for table in self
            .tables
            .iter_mut()
            .filter(|table| **table != PhysAddr::ZERO)
        {
            for slot in 0..TABLE_SLOTS {
                let frame = PhysAddr::new(pages.frame_word(*table, slot));
                if frame != PhysAddr::ZERO {
                    pages.free_frame(frame);
                }
            }
            pages.free_frame(*table);
            *table = PhysAddr::ZERO;
        }
    }

    /// Run `keep` over every frame the first `count` pages name (the frame, its table and its
    /// slot there), emptying each slot whose frame it does not keep. Returns how many it kept.
    fn sift<P: Pages>(
        &mut self,
        pages: &mut P,
        count: u32,
        mut keep: impl FnMut(&mut P, PhysAddr, PhysAddr, u32) -> bool,
    ) -> u32 {
        let mut kept = 0;
        let count = count.min(SECTION_TABLES as u32 * TABLE_SLOTS);
        for index in 0..count {
            let (table, slot) = (
                self.tables[(index / TABLE_SLOTS) as usize],
                index % TABLE_SLOTS,
            );
            if table == PhysAddr::ZERO {
                continue;
            }
            let frame = PhysAddr::new(pages.frame_word(table, slot));
            if frame == PhysAddr::ZERO {
                continue;
            }
            if keep(pages, frame, table, slot) {
                kept += 1;
            } else {
                pages.set_frame_word(table, slot, 0);
            }
        }
        kept
    }

    /// A cached image segment lost its last reference: its first `count` pages' frames go to
    /// Standby with their back-links (the allocator may take them, [`SectionFrames::revive`] takes
    /// them back), its tables kept. A frame another holder has stays with it, its slot emptied.
    /// Returns how many frames wait on Standby.
    pub fn park(&mut self, pages: &mut impl Pages, count: u32) -> u32 {
        self.sift(pages, count, |pages, frame, _, _| pages.cache_frame(frame))
    }

    /// A parked segment is referenced again: each frame still its own comes back from Standby (no
    /// read); a slot whose frame the allocator took is emptied, remade when a view needs it.
    /// Returns how many frames came back.
    pub fn revive(&mut self, pages: &mut impl Pages, count: u32) -> u32 {
        self.sift(pages, count, |pages, frame, table, slot| {
            pages.reclaim_frame(frame, table, slot)
        })
    }

    /// A parked segment is purged: each frame still its own goes back (off Standby), its tables
    /// with them; a frame the allocator took meanwhile is no longer the segment's to give.
    pub fn release_parked(&mut self, pages: &mut impl Pages, count: u32) {
        self.revive(pages, count);
        self.release(pages);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::mem::phys::PhysWord;
    use crate::mem::pte::EntryWord;
    use crate::mem::testkit::{space, FakePages as Fake};
    use crate::mem::vm::{Kind, Maximum, MEM_MAPPED, PAGE, PAGE_READONLY, PAGE_READWRITE};

    /// Pages over a real frame database (frame ids 1..TABLE, physical = id * PAGE), its frames'
    /// words in a map: the image cache's parking, revival and the allocator's repurposing as the
    /// kernel's [`CurrentPages`] runs them.
    struct DbPages {
        db: crate::mem::frame::FrameDb,
        words: HashMap<(PhysAddr, u32), PhysWord>,
    }

    impl DbPages {
        /// A database whose every frame is free.
        fn new() -> DbPages {
            use crate::mem::frame::{ColorTables, FrameDb, FrameEntry, NoHooks};
            const TABLE: usize = 32;
            let table: &'static mut [FrameEntry] =
                Box::leak(vec![FrameEntry::new(); TABLE].into_boxed_slice());
            let buckets: &'static mut ColorTables = Box::leak(Box::new(ColorTables::new()));
            let mut db = FrameDb::new(
                table,
                buckets,
                crate::mem::frame::DEFAULT_COLOR_COUNT,
                NoHooks,
            );
            db.release_run(
                PhysAddr::new(PAGE).pfn()..PhysAddr::new(TABLE as u32 * PAGE).pfn(),
                crate::mem::frame::FrameState::Free,
            );
            DbPages {
                db,
                words: HashMap::new(),
            }
        }

        fn state(&self, frame: PhysAddr) -> crate::mem::frame::FrameState {
            self.db.entry(frame.pfn()).state
        }

        /// Another use takes every frame the allocator has, standby ones included.
        fn exhaust(&mut self) -> Vec<PhysAddr> {
            let mut taken = Vec::new();
            while let Some(fid) = self.db.try_allocate(crate::mem::frame::PRIMARY_COLOR) {
                taken.push(fid.addr());
            }
            taken
        }
    }

    impl Pages for DbPages {
        fn entry(&self, _va: u32) -> EntryWord {
            0
        }

        fn set_entry(&mut self, _va: u32, _entry: EntryWord) {}

        fn zeroed_frame(&mut self) -> Option<PhysAddr> {
            let fid = self.db.try_allocate(crate::mem::frame::PRIMARY_COLOR)?;
            self.words.retain(|&(frame, _), _| frame != fid.addr());
            Some(fid.addr())
        }

        fn free_frame(&mut self, frame: PhysAddr) {
            if self.db.unshare(frame.pfn()) {
                self.db
                    .release(frame.pfn(), crate::mem::frame::FrameState::Free);
            }
        }

        fn share_frame(&mut self, frame: PhysAddr) {
            self.db.share(frame.pfn());
        }

        fn frame_shared(&self, frame: PhysAddr) -> bool {
            self.db.entry(frame.pfn()).share_count > 0
        }

        fn copy_frame(&mut self, _from: PhysAddr, _to: PhysAddr) {}

        fn frame_word(&self, frame: PhysAddr, index: u32) -> PhysWord {
            *self.words.get(&(frame, index)).unwrap_or(&0)
        }

        fn set_frame_word(&mut self, frame: PhysAddr, index: u32, value: PhysWord) {
            self.words.insert((frame, index), value);
        }

        fn link_frame(&mut self, frame: PhysAddr, table: PhysAddr, slot: u32) {
            let prototype = crate::mem::frame::Prototype::new(table.pfn(), slot);
            self.db.link_prototype(frame.pfn(), prototype);
        }

        fn reclaim_frame(&mut self, frame: PhysAddr, table: PhysAddr, slot: u32) -> bool {
            let prototype = crate::mem::frame::Prototype::new(table.pfn(), slot);
            self.db.reclaim_prototype(frame.pfn(), prototype)
        }

        fn cache_frame(&mut self, frame: PhysAddr) -> bool {
            self.db.park_prototype(frame.pfn())
        }
    }

    /// A cached image's frames wait on Standby, still available to the allocator, and its revival
    /// takes them back as they were: no page is made (read) again.
    #[test]
    fn a_cached_image_revives_without_reading() {
        use crate::mem::frame::FrameState;
        let mut pages = DbPages::new();
        let mut image = SectionFrames::empty();
        let mut reads = 0;
        let frames: Vec<PhysAddr> = (0..3)
            .map(|page| image.image_frame(&mut pages, page, |_| reads += 1).unwrap())
            .collect();
        pages.set_frame_word(frames[1], 0, 0x5A5A);
        let available = pages.db.available();

        assert_eq!(image.park(&mut pages, 3), 3, "every frame parked");
        assert!(frames
            .iter()
            .all(|&frame| pages.state(frame) == FrameState::Standby));
        assert_eq!(pages.db.available(), available + 3, "available again");
        assert_eq!(image.made(&pages, 1), Some(frames[1]), "still named");

        assert_eq!(image.revive(&mut pages, 3), 3, "every frame came back");
        assert!(frames
            .iter()
            .all(|&frame| pages.state(frame) == FrameState::Active));
        assert_eq!(pages.db.available(), available);
        for (page, &frame) in frames.iter().enumerate() {
            assert_eq!(
                image.image_frame(&mut pages, page as u32, |_| reads += 1),
                Ok(frame)
            );
        }
        assert_eq!(reads, 3, "nothing read again");
        assert_eq!(pages.frame_word(frames[1], 0), 0x5A5A, "the page as it was");
        assert!(pages.db.audit().is_ok());
    }

    /// The allocator may take a cached image's frames: the frame loses its link to the segment's
    /// slot, so the revival finds the slot no longer its own, empties it, and the page is made
    /// again when a view needs it — the frame's new user is never handed to the segment.
    #[test]
    fn a_cached_frame_the_allocator_takes_is_no_longer_the_images() {
        use crate::mem::frame::FrameState;
        let mut pages = DbPages::new();
        let mut image = SectionFrames::empty();
        let frames: Vec<PhysAddr> = (0..2)
            .map(|page| image.image_frame(&mut pages, page, |_| ()).unwrap())
            .collect();
        image.park(&mut pages, 2);
        // Another use takes every frame, the parked ones last (Standby comes after Free).
        let taken = pages.exhaust();
        assert!(frames.iter().all(|frame| taken.contains(frame)));
        // It gives one back, to the free list; the other stays in use.
        pages.free_frame(frames[0]);
        assert_eq!(pages.state(frames[0]), FrameState::Free);

        assert_eq!(image.revive(&mut pages, 2), 0, "neither is the image's");
        assert_eq!(image.made(&pages, 0), None, "the slots are emptied");
        assert_eq!(image.made(&pages, 1), None);
        assert_eq!(
            pages.state(frames[1]),
            FrameState::Active,
            "left to its user"
        );
        // The page is made again from a fresh frame.
        let mut reads = 0;
        let again = image.image_frame(&mut pages, 0, |_| reads += 1).unwrap();
        assert_eq!(reads, 1);
        assert_ne!(again, frames[1]);
        assert!(pages.db.audit().is_ok());
    }

    /// A cached image purged (its file deleted, cut or written, or its record needed) gives back
    /// the frames still its own, and its tables, and nothing it no longer owns.
    #[test]
    fn a_purged_image_gives_back_only_its_own_frames() {
        use crate::mem::frame::FrameState;
        let mut pages = DbPages::new();
        let free = pages.db.available();
        let mut image = SectionFrames::empty();
        let frames: Vec<PhysAddr> = (0..3)
            .map(|page| image.image_frame(&mut pages, page, |_| ()).unwrap())
            .collect();
        image.park(&mut pages, 3);
        // One parked frame goes to another use, which keeps it.
        let mut taken = Vec::new();
        while let Some(fid) = pages.db.try_allocate(crate::mem::frame::PRIMARY_COLOR) {
            taken.push(fid.addr());
            if taken.contains(&frames[0]) {
                break;
            }
        }
        for &frame in taken.iter().filter(|&&frame| frame != frames[0]) {
            pages.free_frame(frame);
        }

        image.release_parked(&mut pages, 3);
        assert_eq!(pages.state(frames[0]), FrameState::Active, "its user's");
        assert_eq!(pages.state(frames[1]), FrameState::Free);
        assert_eq!(pages.state(frames[2]), FrameState::Free);
        assert_eq!(
            pages.db.available(),
            free - 1,
            "everything but the taken frame is back, the table too"
        );
        assert_eq!(pages.db.list_total(FrameState::Standby), 0);
        assert!(pages.db.audit().is_ok());
    }

    /// A section's frames are made once, as first needed, and held by the section and by each view
    /// mapping them: a view's release leaves them to the section, the section's leaves them to the
    /// views still mapping them, and the last holder gives each back (its tables with the section).
    #[test]
    fn section_frames_go_with_their_last_holder() {
        let mut vm = space();
        let mut pages = Fake::default();
        let mut section = SectionFrames::empty();
        let mut filled = 0;
        let first = section.frame(&mut pages, 0, |_| filled += 1).unwrap();
        assert_eq!(
            section.frame(&mut pages, 0, |_| filled += 1),
            Ok(first),
            "made once"
        );
        assert_eq!(filled, 1);
        assert_eq!(section.made(&pages, 0), Some(first));
        assert_eq!(section.made(&pages, 1), None);
        let one = vm
            .reserve(None, PAGE, PAGE_READWRITE, Kind::Mapped(Maximum::Write))
            .unwrap();
        let two = vm
            .reserve(None, PAGE, PAGE_READWRITE, Kind::Mapped(Maximum::Write))
            .unwrap();
        vm.map_shared(&mut pages, one, first, PAGE_READWRITE)
            .unwrap();
        vm.map_shared(&mut pages, two, first, PAGE_READONLY)
            .unwrap();
        assert_eq!(vm.query(&pages, one).mem_type, MEM_MAPPED);
        vm.release(&mut pages, one).unwrap();
        assert!(
            !pages.freed.contains(&first),
            "the section and the other view still hold it"
        );
        section.release(&mut pages);
        assert!(
            !pages.freed.contains(&first),
            "the other view still maps it"
        );
        assert_eq!(pages.freed.len(), 1, "the section's table went with it");
        vm.release(&mut pages, two).unwrap();
        assert!(pages.freed.contains(&first), "its last holder gave it back");
        assert_eq!(
            section.frame(&mut Fake::default(), (SECTION_TABLES * 1024) as u32, |_| ()),
            Err(VmError::NoMemory),
            "past the largest section"
        );
    }
}
