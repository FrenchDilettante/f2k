//! A section's take of its file's segment, of either kind: the one the file's record names while it
//! lives (revived from the cache when it is cached), else a new one. A file's data sections share
//! its one data segment as its image sections share its image segment (Windows 2000's
//! `SectionObjectPointers->DataSectionObject` and `ImageSectionObject`), so every view of the file
//! maps the same frames.

use super::*;
use crate::mem::vm::Pages;

/// What a section's take of its file's segment did ([`Directory::take_segment`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Taken {
    /// The segment, referenced for the section; none when no record was left for a new one.
    pub segment: Option<SegmentId>,
    /// Whether the take made it (the file had none, or only a stale id): the caller names it in
    /// the file's record and counts the file mapped once more.
    pub made: bool,
    /// The cached segment purged to make room for the new one, for the caller to finish once the
    /// directory is released.
    pub evicted: Option<Followup>,
}

impl Directory {
    /// The segment a new section of a file takes, `current` the one its record names: that one
    /// while it lives, referenced (a cached one revived first: the frames it parked and still owns
    /// come back off Standby through `pages`, no page read again), grown to `new`'s size when the
    /// section is larger; else `new`, made with one reference (room made for it first, see
    /// [`Directory::make_room_for_segment`]), holding a reference on its file object.
    pub fn take_segment(
        &mut self,
        pages: &mut impl Pages,
        current: Option<SegmentId>,
        new: Segment,
    ) -> Taken {
        if let Some(id) = current.filter(|&id| self.segment(id).is_some()) {
            let cached = self.segment_cached(id);
            let held = self.reference_segment(id);
            debug_assert!(held, "the file's segment lives");
            let record = self.segment(id).expect("held");
            if cached && record.parked {
                let count = record.pages();
                record.frames.revive(pages, count);
                record.parked = false;
            }
            record.size = record.size.max(new.size);
            return Taken {
                segment: Some(id),
                made: false,
                evicted: None,
            };
        }
        let evicted = self.make_room_for_segment();
        let segment = self.create_segment(new);
        if segment.is_some() {
            let held = self.reference(new.file_object);
            debug_assert!(held, "the section's file object lives");
        }
        Taken {
            made: segment.is_some(),
            segment,
            evicted,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::file::{Context, FileRecordId};
    use crate::mem::testkit::FakePages;
    use crate::ob::testkit::*;

    /// A file object open on the file whose record is `record`, its handle closed (the section's
    /// open has its reference).
    fn file_object(directory: &mut Directory, record: u16) -> ObjectId {
        let context = Context::Disk(FileRecordId::at(record));
        let file = directory.create_file(context, 1, 0x8000_0000, 1).unwrap();
        published(directory, file);
        file
    }

    /// A file's data section, as NtCreateSection makes one of its segment and publishes it.
    fn data_section(directory: &mut Directory, segment: SegmentId, size: u32) -> ObjectId {
        let id = directory
            .create_section(SectionObject {
                size,
                paging_file: false,
                writable: true,
                data: Some(segment),
                ..SectionObject::none()
            })
            .unwrap();
        published(directory, id);
        id
    }

    /// The file's first data section makes its segment, holding the file object; a second
    /// section of the file, larger, shares it — one segment, grown to the larger size — and each
    /// view holds its section, so the segment lives while any of them does.
    #[test]
    fn a_files_data_sections_share_one_segment() {
        let directory = directory();
        let mut pages = FakePages::default();
        let file = file_object(directory, 3);
        let first = directory.take_segment(&mut pages, None, Segment::data(file, 0x3000));
        assert!(first.made && first.evicted.is_none());
        let segment = first.segment.unwrap();
        assert_eq!(directory.segment(segment).unwrap().image_base, 0, "data");
        assert_eq!(
            directory.header(file).unwrap().snapshot(),
            (2, 1),
            "the segment holds the file object"
        );
        let one = data_section(directory, segment, 0x3000);

        let second = directory.take_segment(&mut pages, Some(segment), Segment::data(file, 0x5000));
        assert_eq!(
            second,
            Taken {
                segment: Some(segment),
                made: false,
                evicted: None
            },
            "shared"
        );
        assert_eq!(directory.segments.live(), 1, "one segment for the file");
        assert_eq!(directory.segment(segment).unwrap().pages(), 5, "grown");
        let two = data_section(directory, segment, 0x5000);
        // A view of each holds its section past its handle.
        assert!(directory.reference(one) && directory.reference(two));
        assert_eq!(closed(directory, one), vec![]);
        assert_eq!(closed(directory, two), vec![]);
        assert_eq!(directory.release_mapping(Mapping::Section(one)), None);
        assert!(directory.segment(segment).is_some(), "the other view's");
        // The last view's section goes, and its segment is cached, its frames to park.
        assert_eq!(
            directory.release_mapping(Mapping::Section(two)),
            Some(Followup::Park(segment))
        );
        assert!(directory.segment_cached(segment));
        assert!(directory.caches_record(FileRecordId::at(3)));
    }

    /// A cached data segment is revived by the file's next section, its parked state cleared; a
    /// purge (the file cut, overwritten, written or deleted) gives its frames and file object
    /// back, and the file's next section makes a new one under a new generation.
    #[test]
    fn a_cached_data_segment_revives_and_purges() {
        let directory = directory();
        let mut pages = FakePages::default();
        let file = file_object(directory, 5);
        let segment = directory
            .take_segment(&mut pages, None, Segment::data(file, 0x2000))
            .segment
            .unwrap();
        assert_eq!(
            directory.dereference_segment(segment),
            Some(Followup::Park(segment))
        );
        directory.segment(segment).unwrap().parked = true;
        let revived =
            directory.take_segment(&mut pages, Some(segment), Segment::data(file, 0x1000));
        assert_eq!(revived.segment, Some(segment));
        assert!(!revived.made);
        let record = directory.segment(segment).unwrap();
        assert!(!record.parked, "its frames are back in use");
        assert_eq!(record.pages(), 2, "never shrunk");
        assert!(!directory.segment_cached(segment), "active");
        // Cached again, a purge takes it with its frames and file.
        assert_eq!(
            directory.dereference_segment(segment),
            Some(Followup::Park(segment))
        );
        assert_eq!(
            directory.purge_segment(segment),
            Some(Followup::Section {
                frames: crate::mem::vm::SectionFrames::empty(),
                file_object: Some(file),
                parked: None,
            })
        );
        assert!(directory.segment(segment).is_none(), "its id is stale");
        // The record still names the stale id: the next section makes a new segment.
        let again = directory.take_segment(&mut pages, Some(segment), Segment::data(file, 0x2000));
        assert!(again.made);
        assert_ne!(again.segment, Some(segment));
    }

    /// Past the cache's bound, a data segment's take makes room by purging the least recently
    /// cached segment, of either kind; a segment not made (no page left) takes no reference on
    /// the file.
    #[test]
    fn a_take_makes_room_from_the_cache() {
        let directory = directory();
        let mut pages = FakePages::default();
        let file = file_object(directory, 1);
        let image = directory
            .take_segment(&mut pages, None, Segment::new(file, 0x1000_0000, 0x1000))
            .segment
            .unwrap();
        assert_eq!(
            directory.dereference_segment(image),
            Some(Followup::Park(image))
        );
        for _ in 1..SEGMENTS {
            assert!(
                directory
                    .take_segment(&mut pages, None, Segment::data(file, 0x1000))
                    .made
            );
        }
        let taken = directory.take_segment(&mut pages, None, Segment::data(file, 0x1000));
        assert!(taken.made);
        assert!(
            matches!(taken.evicted, Some(Followup::Section { file_object: Some(f), .. }) if f == file),
            "the cached image went"
        );
        assert!(directory.segment(image).is_none());
        let references = directory.header(file).unwrap().snapshot();
        page_budget(0);
        let refused = until_refused(|| {
            directory
                .take_segment(&mut pages, None, Segment::data(file, 0x1000))
                .segment
        });
        let failed = directory.take_segment(&mut pages, None, Segment::data(file, 0x1000));
        assert_eq!(failed.segment, None);
        assert!(!failed.made);
        assert_eq!(
            directory.header(file).unwrap().snapshot().0,
            references.0 + refused.len() as u32,
            "only the made ones hold the file object"
        );
    }

    /// A data section deleted while no view holds it drops its hold on its segment: the last one
    /// caches the segment; a leaked one swept at quiescence takes its segment with it.
    #[test]
    fn a_data_section_holds_its_segment() {
        let directory = directory();
        let mut pages = FakePages::default();
        let file = file_object(directory, 2);
        let segment = directory
            .take_segment(&mut pages, None, Segment::data(file, 0x1000))
            .segment
            .unwrap();
        let section = data_section(directory, segment, 0x1000);
        assert_eq!(closed(directory, section), vec![Followup::Park(segment)]);
        let leaked = directory
            .take_segment(&mut pages, Some(segment), Segment::data(file, 0x1000))
            .segment
            .unwrap();
        data_section(directory, leaked, 0x1000);
        let (leaks, followups) = sweep(directory);
        assert_eq!(leaks, 2, "the section, and the file object's handle");
        assert!(
            followups.iter().any(|followup| matches!(
                followup,
                Followup::Section { file_object: Some(f), .. } if *f == file
            )),
            "its segment went with it, not into the cache"
        );
        assert!(directory.segment(segment).is_none());
    }
}
