//! A file's segments, as its sections and views reach them: the section's take of its file's
//! segment at NtCreateSection (either kind, [`create_segment_section`]), a file view's fault on its
//! file's data segment ([`segment_in`]), a write view's write-back at its unmap and at its
//! process's end ([`write_back_view`]), WriteFile's bytes into the data segment's resident pages
//! ([`data_written`]), and the segments' purges when their file changes.
//!
//! As on Windows 2000, every data section of a file is a section of its one data segment (the
//! file's `SectionObjectPointers->DataSectionObject`), so every view of the file — in one process
//! or several, through one section or several — maps the segment's frames: a write through one view
//! is seen at once through the others. A write view's unmap writes back the pages it wrote (its
//! entries' dirty bits), not every page it touched. The segment's last reference caches it, as an
//! image's: its frames parked on Standby, taken back by the file's next section without a read,
//! the file's changes (cut, overwritten, deleted, written while it is cached) purging it.
//!
//! Deviations, until the cache manager's slices: ReadFile reads the disk, so it sees a view's
//! write only once the view's unmap (or its process's end) has written it back; Windows 2000's
//! ReadFile copies from the same pages. WriteFile writes the disk and the segment's resident pages
//! in step ([`data_written`]), so a view sees it at once, as on Windows 2000. Dirty pages are
//! written synchronously at the unmap; Windows 2000's mapped page writer writes them later.

use super::*;

/// The write-back of a view's written pages, from `[base, end)` mapped from `view_offset` of a
/// file of `file_size` bytes: for each page the view wrote ([`crate::mem::segment::dirty_pages`]),
/// the frame's page is read (`read_frame`) and written at the page's file offset (`write_file`,
/// clamped to the file's size). False when a read or a write failed.
pub fn write_back_pages(
    pages: &impl crate::mem::vm::Pages,
    base: u32,
    end: u32,
    view_offset: u32,
    file_size: u32,
    read_frame: &mut impl FnMut(crate::mem::phys::PhysAddr, &mut [u8]) -> bool,
    write_file: &mut impl FnMut(u32, &[u8]) -> bool,
) -> bool {
    let mut buf = [0u8; crate::mem::vm::PAGE as usize];
    for va in crate::mem::segment::dirty_pages(pages, base, end) {
        if !read_frame(crate::mem::pte::frame_of(pages.entry(va)), &mut buf) {
            return false;
        }
        if let Some((offset, len)) = write_back_span(view_offset, base, va, file_size) {
            if !write_file(offset, &buf[..len]) {
                return false;
            }
        }
    }
    true
}

/// The pages `len` bytes written at file offset `offset` cover: each page's index, where in the
/// page the bytes start, and which of the written bytes it takes.
pub fn written_spans(
    offset: u32,
    len: usize,
) -> impl Iterator<Item = (u32, usize, core::ops::Range<usize>)> {
    let page = crate::mem::vm::PAGE as usize;
    let mut done = 0;
    core::iter::from_fn(move || {
        if done >= len {
            return None;
        }
        let at = offset as usize + done;
        let take = (page - at % page).min(len - done);
        let span = ((at / page) as u32, at % page, done..done + take);
        done += take;
        Some(span)
    })
}

#[cfg(target_arch = "x86")]
pub use target::*;

#[cfg(target_arch = "x86")]
mod target {
    use super::*;
    use crate::fs::file::{with_records, FileRecord, FileRecordId};
    use crate::mem::pte::EntryWord;
    use crate::mem::segment::{map_segment_page, segment_frame};
    use crate::mem::vm::{CurrentPages, Kind, Maximum, Pages, Region, View, PAGE};
    use crate::nt::call::{NtResult, UserAddr, UserPtr};
    use crate::ob::{self, ObjectId, ObjectType, SegmentId};

    /// Which of a file's segments: its image's, or its data's (the record's section object
    /// pointers' two).
    #[derive(Clone, Copy)]
    pub enum SegmentKind {
        Image,
        Data,
    }

    impl SegmentKind {
        /// The segment the file's record names, of this kind.
        fn of(self, record: &FileRecord) -> Option<SegmentId> {
            match self {
                SegmentKind::Image => record.image,
                SegmentKind::Data => record.data,
            }
        }

        /// The record's name for its segment of this kind.
        fn slot(self, record: &mut FileRecord) -> &mut Option<SegmentId> {
            match self {
                SegmentKind::Image => &mut record.image,
                SegmentKind::Data => &mut record.data,
            }
        }
    }

    /// The file `record`'s segment of `kind`, when it is cached (or, with `detach`, active too),
    /// is purged: its frames and its file given back once nothing maps it, and the file's next
    /// section of the kind makes a segment of its own.
    pub fn flush_segment(record: FileRecordId, kind: SegmentKind, detach: bool) {
        let Some(segment) = with_records(|records| kind.of(records.get(record))) else {
            return;
        };
        let purged = ob::locked(|directory| {
            let cached = directory.segment_cached(segment);
            (cached || detach).then(|| directory.purge_segment(segment))
        });
        let Some(followup) = purged else {
            return;
        };
        with_records(|records| {
            let name = kind.slot(records.get_mut(record));
            if *name == Some(segment) {
                *name = None;
            }
        });
        if let Some(followup) = followup {
            ob::finish(followup);
        }
    }

    /// The file `record`'s segments, when cached, are purged: the file is about to be cut,
    /// overwritten or deleted (Windows 2000's MmFlushImageSection and MmCanFileBeTruncated, which
    /// FastFat asks before each). An active one stays: the file is mapped, and the change is
    /// refused.
    pub fn purge_cached_image(record: FileRecordId) {
        flush_segment(record, SegmentKind::Image, false);
        flush_segment(record, SegmentKind::Data, false);
    }

    /// The file `record` is about to be opened for writing (Windows 2000's
    /// MmFlushImageSection(MmFlushForWrite), which FastFat asks before an open for FILE_WRITE_DATA
    /// or delete-on-close): false while its image segment is active (an image section or a view
    /// holds it), the open to be refused; a cached one is purged first. Its data segment is no
    /// bar: a mapped file may be written.
    pub fn flush_image_for_write(record: FileRecordId) -> bool {
        flush_segment(record, SegmentKind::Image, false);
        let Some(segment) = with_records(|records| records.get(record).image) else {
            return true;
        };
        ob::locked(|directory| directory.segment(segment).is_none())
    }

    /// The file `record` is written: its image segment is no longer its image. A cached one is
    /// purged; an active one — only when the write's handle was opened before the image was
    /// mapped: an open for writing is refused while it is in use (see
    /// [`flush_image_for_write`]) — detached, so the file's next image section reads the file
    /// again, and the segment is deleted, not cached, with its last reference.
    pub fn forget_image(record: FileRecordId) {
        flush_segment(record, SegmentKind::Image, true);
    }

    /// `bytes` were written to the file `record` at `offset` (WriteFile): its data segment's pages
    /// that are resident take them too, so every view sees the write at once, as Windows 2000's
    /// views and its cache share the pages. A cached data segment is purged instead (its frames
    /// may be on Standby, another's to take): the next section reads the file again.
    pub fn data_written(record: FileRecordId, offset: u32, bytes: &[u8]) {
        let Some(segment) = with_records(|records| records.get(record).data) else {
            return;
        };
        let cached = ob::locked(|directory| {
            if directory.segment_cached(segment) {
                return true;
            }
            if let Some(segment) = directory.segment(segment) {
                for (index, within, span) in written_spans(offset, bytes.len()) {
                    if let Some(frame) = segment.frames.made(&CurrentPages, index) {
                        crate::mem::paging::write_frame(frame, within, &bytes[span]);
                    }
                }
            }
            false
        });
        if cached {
            flush_segment(record, SegmentKind::Data, false);
        }
    }

    /// NtCreateSection of a section of the file `record`'s segment of `kind` (see `sync`'s create):
    /// the segment its record names while it lives, else `new`, made now (see
    /// [`ob::Directory::take_segment`]). A new segment holds the file's object and counts the file
    /// mapped (`made` then runs on it, inside the directory's hold); the section, `section` of the
    /// segment, holds the segment, whose last reference gives both back.
    #[allow(clippy::too_many_arguments)]
    pub fn create_segment_section(
        passive: &mut crate::level::At<crate::level::Passive>,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
        record: FileRecordId,
        kind: SegmentKind,
        new: ob::Segment,
        made: impl FnOnce(&mut ob::Directory, SegmentId),
        section: impl FnOnce(&ob::Segment, SegmentId) -> ob::SectionObject,
    ) -> NtResult {
        // What a section refused leaves (its new segment's frames and file), and the cached
        // segment purged to make room for a new one, finished once the directory is released.
        let mut left = None;
        let mut evicted = None;
        let result = crate::nt::sync::create(
            passive,
            slot,
            access,
            attributes,
            ObjectType::Section,
            |directory| {
                let current = with_records(|records| kind.of(records.get(record)));
                let taken = directory.take_segment(&mut CurrentPages, current, new);
                evicted = taken.evicted;
                let segment = taken.segment?;
                if taken.made {
                    made(directory, segment);
                    with_records(|records| {
                        let record = records.get_mut(record);
                        record.user_mapped += 1;
                        *kind.slot(record) = Some(segment);
                    });
                }
                let body = section(directory.segment(segment).expect("held"), segment);
                let id = directory.create_section(body);
                if id.is_none() {
                    // No section record: the segment's reference goes back (and a new segment
                    // with it).
                    left = directory.dereference_segment(segment);
                }
                // A failed publication deletes the section, which drops its hold on the segment.
                id
            },
        );
        for followup in [evicted, left].into_iter().flatten() {
            ob::finish(followup);
        }
        result
    }

    /// NtCreateSection of a file's data section, `plan` its size and whether its views may write:
    /// a section of the file's one data segment (see [`create_segment_section`]), which a new
    /// segment makes `plan`'s size, an existing one grows to.
    pub fn create_data_section(
        passive: &mut crate::level::At<crate::level::Passive>,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
        file_object: ObjectId,
        plan: Plan,
    ) -> NtResult {
        let record = mapped_record(
            ob::lock(passive)
                .file(file_object)
                .expect("the handle's file object lives"),
        );
        create_segment_section(
            passive,
            slot,
            access,
            attributes,
            record,
            SegmentKind::Data,
            ob::Segment::data(file_object, plan.size),
            |_, _| (),
            |_, segment| ob::SectionObject {
                paging_file: false,
                size: plan.size,
                writable: plan.writable,
                data: Some(segment),
                ..ob::SectionObject::none()
            },
        )
    }

    /// The fault on a file view's prototype entry (the backing arms' Section resolution): the
    /// file's data segment's frame for the page — made now when no view needed it yet, its bytes
    /// read from the file with the directory released (see [`crate::mem::segment`]) — mapped
    /// shared with the entry's protection, writable only in a view that may write its section.
    /// When no frame is left, `relieve` runs once and the allocation is retried once. True when
    /// the page is mapped now, or its entry changed meanwhile, for the retried access to resolve.
    pub fn segment_in(
        pages: &mut impl Pages,
        page: u32,
        entry: EntryWord,
        relieve: &mut impl FnMut() -> bool,
    ) -> bool {
        let index = crate::mem::backing::section_index_of(entry);
        let process = crate::process::pool::address_space();
        let view = process.with_space(|space| {
            let region = space.region_at(page)?;
            let Kind::Mapped(maximum) = region.kind else {
                return None;
            };
            match space.view_at(region.base)? {
                ob::Mapping::Section(section) => Some((section, maximum == Maximum::Write)),
                ob::Mapping::Image(_) => None,
            }
        });
        let Some((section, writes)) = view else {
            return false;
        };
        // The view holds its section, and the section its segment and the segment's file.
        let Some((segment, record)) = ob::locked(|directory| {
            let segment = directory.section(section)?.data?;
            let file_object = directory.segment(segment)?.file_object;
            Some((segment, directory.file(file_object)?.disk()?))
        }) else {
            return false;
        };
        let frame = match take_frame(pages, segment, index, None, relieve) {
            Some(Some(frame)) => frame,
            Some(None) => {
                let Some(mut buf) = crate::mem::demand::target::PageBuf::claim() else {
                    return false;
                };
                buf.as_mut().fill(0);
                if !read_page(record, index, buf.as_mut()) {
                    return false;
                }
                match take_frame(pages, segment, index, Some(buf.as_ref()), relieve) {
                    Some(Some(frame)) => frame,
                    _ => return false,
                }
            }
            None => return false,
        };
        // Mapped in the space's hold: an unmap releases the view's pages in one of its own.
        process.with_space(|_| map_segment_page(pages, page, entry, frame, writes))
            || pages.entry(page) != entry
    }

    /// The segment's frame for page `index`, held for a view (see [`segment_frame`]): none when
    /// the segment is gone or no frame is left even after `relieve`, `Some(None)` when the page is
    /// not made and `read` is none.
    fn take_frame(
        pages: &mut impl Pages,
        segment: SegmentId,
        index: u32,
        read: Option<&[u8]>,
        relieve: &mut impl FnMut() -> bool,
    ) -> Option<Option<crate::mem::phys::PhysAddr>> {
        for retry in [false, true] {
            let taken = ob::locked(|directory| {
                let frames = &mut directory.segment(segment)?.frames;
                Some(segment_frame(pages, frames, index, read))
            })?;
            match taken {
                Ok(frame) => return Some(frame),
                // The relief runs outside the directory's hold: it may write to the paging file.
                Err(_) if !retry && relieve() => {}
                Err(_) => return None,
            }
        }
        None
    }

    /// The file `record`'s page `index` into `buf`: the file's bytes there, the rest of the page
    /// zero. False on an I/O failure, or for a page past the file's end.
    fn read_page(
        record: FileRecordId,
        index: u32,
        buf: &mut [u8; crate::mem::pageout::PAGE_SIZE],
    ) -> bool {
        let file = crate::fs::io::file_at(record);
        let offset = index * PAGE;
        let len = file.size.saturating_sub(offset).min(PAGE) as usize;
        len > 0 && crate::fs::io::read_file_at(&file, offset, &mut buf[..len]).is_some()
    }

    /// Write the pages a view wrote back to its file, when the view may write its section (a
    /// [`Maximum::Write`] view of a file's data section; `region` its region): each present page
    /// of the view's region whose entry the hardware marked dirty is read from its frame — the
    /// file's data segment's — and written at its file offset. Nothing for a paging-file section
    /// (its pages live in the store), a read or copy-on-write view (their writes never reached the
    /// segment's frames), or an image. Runs at the unmap and at the view's process's end, on the
    /// view's address space, before its pages go.
    pub fn write_back_view(view: &View, region: &Region) -> Result<(), NtStatus> {
        if !matches!(region.kind, Kind::Mapped(Maximum::Write)) {
            return Ok(());
        }
        let ob::Mapping::Section(object) = view.mapping else {
            return Ok(());
        };
        let record = ob::locked(|directory| {
            let segment = directory.section(object)?.data?;
            let file_object = directory.segment(segment)?.file_object;
            directory.file(file_object)?.disk()
        });
        let Some(record) = record else {
            return Ok(());
        };
        // The file is written: its image, cached or mapped, is no longer what it holds.
        forget_image(record);
        let mut file = crate::fs::io::file_at(record);
        let mut written = 0;
        let ok = write_back_pages(
            &CurrentPages,
            region.base,
            region.base + region.size,
            view.offset,
            file.size,
            &mut |frame, out| {
                crate::mem::paging::read_frame(frame, 0, out);
                true
            },
            &mut |offset, bytes| {
                written += 1;
                crate::fs::fat32::volume::with_boot_volume(|volume| {
                    crate::fs::fat32::write::write_at(volume, &mut file, offset, bytes)
                })
                .is_some_and(|result| result.is_ok())
            },
        );
        if written != 0 {
            crate::klog!(
                Debug,
                "section",
                "section: a write view's unmap wrote {written} of its {} pages",
                region.size / PAGE
            );
        }
        if !ok {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        // The file as the writes left it goes back to its record.
        crate::fs::io::store_file(record, file);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::testkit::FakePages;

    /// The write-back pass over a view: only the pages the view wrote (present and dirty) are
    /// read from their frames and written at their file offsets (clamped to the file's size); a
    /// page only read, or not present, is skipped, and a failed read or write fails the pass.
    #[test]
    fn the_write_back_pass_writes_each_dirty_page_at_its_offset() {
        use crate::mem::phys::PhysAddr;
        use crate::mem::pte::DIRTY;
        use crate::mem::vm::{encode, PAGE, PAGE_READWRITE};
        let base = 0x40_0000;
        let file_size = 0x3800; // three pages and a half
        let mut pages = FakePages::default();
        // Page 0 written on frame 0x10_0000, page 1 only read, page 2 not present, page 3 written
        // on 0x13_0000.
        let frame = |at: u32| PhysAddr::new(at);
        pages
            .entries
            .insert(base, encode(frame(0x10_0000), PAGE_READWRITE) | DIRTY);
        pages
            .entries
            .insert(base + PAGE, encode(frame(0x11_0000), PAGE_READWRITE));
        pages.entries.insert(
            base + 3 * PAGE,
            encode(frame(0x13_0000), PAGE_READWRITE) | DIRTY,
        );

        // Each frame's page holds its frame number as the first byte; the writes record the
        // offset, the length and the first byte.
        let mut reads = Vec::new();
        let mut writes: Vec<(u32, usize, u8)> = Vec::new();
        let ok = write_back_pages(
            &pages,
            base,
            base + 4 * PAGE,
            0,
            file_size,
            &mut |frame, out| {
                reads.push(frame);
                out.fill(0);
                out[0] = (frame.get() >> 16) as u8;
                true
            },
            &mut |offset, bytes| {
                writes.push((offset, bytes.len(), bytes[0]));
                true
            },
        );
        assert!(ok);
        assert_eq!(
            reads,
            vec![frame(0x10_0000), frame(0x13_0000)],
            "only the written pages, in order"
        );
        assert_eq!(
            writes,
            vec![(0, PAGE as usize, 0x10), (3 * PAGE, 0x800, 0x13)],
            "page 3 writes only the file's remaining 0x800 bytes"
        );

        // A view offset shifts the file offsets; a read or write failure fails the pass.
        let mut writes = Vec::new();
        assert!(write_back_pages(
            &pages,
            base,
            base + 2 * PAGE,
            0x4000,
            0x10_0000,
            &mut |_, out| {
                out.fill(7);
                true
            },
            &mut |offset, bytes| {
                writes.push((offset, bytes.len()));
                true
            },
        ));
        assert_eq!(writes, vec![(0x4000, PAGE as usize)]);
        assert!(!write_back_pages(
            &pages,
            base,
            base + PAGE,
            0,
            0x10_0000,
            &mut |_, _| false,
            &mut |_, _| true,
        ));
        assert!(!write_back_pages(
            &pages,
            base,
            base + PAGE,
            0,
            0x10_0000,
            &mut |_, out| {
                out.fill(0);
                true
            },
            &mut |_, _| false,
        ));
    }

    /// A write's bytes split at the page boundaries, each page told where in it they start.
    #[test]
    fn a_write_splits_at_page_boundaries() {
        let spans: Vec<_> = written_spans(0x0FF0, 0x1020).collect();
        assert_eq!(
            spans,
            vec![
                (0, 0xFF0, 0..0x10),
                (1, 0, 0x10..0x1010),
                (2, 0, 0x1010..0x1020)
            ]
        );
        assert_eq!(
            written_spans(0x2004, 16).collect::<Vec<_>>(),
            vec![(2, 4, 0..16)]
        );
        assert_eq!(written_spans(0, 0).count(), 0);
    }
}
