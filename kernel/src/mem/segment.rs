//! A file view's page from its file's data segment: the fault on a view's prototype entry maps the
//! segment's frame for the page, shared with every other view of the file (Windows 2000 resolves a
//! prototype PTE to the control area's page the same way), so a write through one view is seen at
//! once through the others, in this process and any other.
//!
//! The segment's frame is made the first time a view needs it, its bytes read from the file; the
//! read happens with the object directory released, so a fault takes the frame in two steps
//! ([`segment_frame`] without the page, then with it), and a frame another fault made meanwhile
//! wins. Each view's mapping is one more holder of the frame ([`Pages::share_frame`]), taken while
//! the segment's frames are reached; [`map_segment_page`] maps it, or gives the hold back when the
//! entry changed meanwhile.
//!
//! A view that may write its section ([`super::vm::Maximum::Write`]) maps the frame writable as its
//! protection allows; every other view maps a writable protection copy-on-write, so a FILE_MAP_COPY
//! view's first write takes a private copy and the segment's frame stays the file's.

use super::phys::PhysAddr;
use super::pte::{self, EntryWord};
use super::vm::{self, Pages, SectionFrames, VmError, PAGE};

/// The frame of the segment's page `index` (`frames` are its frames), with one more holder for the
/// view about to map it: the frame made already, or, with `read` (the page's bytes, read from the
/// file), a new one filled from them. None when the page is not made and `read` is none: the
/// caller reads the page and asks again. ERROR_NOT_ENOUGH_MEMORY without a frame.
pub fn segment_frame(
    pages: &mut impl Pages,
    frames: &mut SectionFrames,
    index: u32,
    read: Option<&[u8]>,
) -> Result<Option<PhysAddr>, VmError> {
    let frame = match (frames.made(pages, index), read) {
        (Some(frame), _) => frame,
        (None, None) => return Ok(None),
        (None, Some(bytes)) => {
            // Linked to its slot, so the segment's caching can park it and take it back.
            let frame = frames.image_frame(pages, index, |_| ())?;
            pages.fill_frame(frame, bytes);
            frame
        }
    };
    pages.share_frame(frame);
    Ok(Some(frame))
}

/// The protection a view's page of a segment's frame takes from its entry's: a writable one
/// copy-on-write unless the view may write its section (`writes_section`).
pub fn view_protect(protect: u32, writes_section: bool) -> u32 {
    let base = match protect & 0xFF {
        vm::PAGE_READWRITE if !writes_section => vm::PAGE_WRITECOPY,
        vm::PAGE_EXECUTE_READWRITE if !writes_section => vm::PAGE_EXECUTE_WRITECOPY,
        base => base,
    };
    protect & !0xFF | base
}

/// Map the view's page at `page`, whose prototype entry was `entry` when its fault began, to the
/// segment's `frame` (held for it by [`segment_frame`]), with the entry's protection as
/// [`view_protect`] settles it. False when the entry changed meanwhile (another fault mapped the
/// page, or the view went): the hold is given back and the entry left alone.
pub fn map_segment_page(
    pages: &mut impl Pages,
    page: u32,
    entry: EntryWord,
    frame: PhysAddr,
    writes_section: bool,
) -> bool {
    if pages.entry(page) != entry {
        pages.free_frame(frame);
        return false;
    }
    let protect = view_protect(pte::soft_protect(entry), writes_section);
    vm::map_named_frame(pages, page, frame, protect);
    true
}

/// The pages of `[base, end)` a view wrote: present, and dirty to the hardware. A view's unmap
/// writes these back to the file, and no other (Windows 2000's dirty bit, moved to the frame when
/// the entry goes, decides which pages the mapped page writer writes).
pub fn dirty_pages(pages: &impl Pages, base: u32, end: u32) -> impl Iterator<Item = u32> + '_ {
    (base..end).step_by(PAGE as usize).filter(move |&va| {
        let entry = pages.entry(va);
        entry & pte::PRESENT != 0 && entry & pte::DIRTY != 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::testkit::FakePages;
    use crate::mem::vm::{decode, encode, PAGE_READONLY, PAGE_READWRITE, PAGE_WRITECOPY};

    fn prototype(index: u32, protect: u32) -> EntryWord {
        pte::encode_backing(pte::PROTOTYPE, pte::slot_field(index), protect)
    }

    /// Two views of one file fault the same page: the first makes the segment's frame from the
    /// page it read, the second finds it made (no read) — one frame, each view one more holder,
    /// a write view mapping it writable and a copy view copy-on-write.
    #[test]
    fn two_views_map_one_frame() {
        let mut pages = FakePages::default();
        let mut frames = SectionFrames::empty();
        let (write_view, copy_view) = (0x40_0000, 0x50_0000);
        pages
            .entries
            .insert(write_view, prototype(3, PAGE_READWRITE));
        pages
            .entries
            .insert(copy_view, prototype(3, PAGE_READWRITE));

        assert_eq!(
            segment_frame(&mut pages, &mut frames, 3, None),
            Ok(None),
            "not made"
        );
        let bytes = [0x5Au8; PAGE as usize];
        let frame = segment_frame(&mut pages, &mut frames, 3, Some(&bytes))
            .unwrap()
            .unwrap();
        assert_eq!(
            pages.frame_word(frame, 0).to_le_bytes()[0],
            0x5A,
            "filled from the read"
        );
        assert!(map_segment_page(
            &mut pages,
            write_view,
            prototype(3, PAGE_READWRITE),
            frame,
            true
        ));
        let again = segment_frame(&mut pages, &mut frames, 3, None).unwrap();
        assert_eq!(again, Some(frame), "made: no read");
        assert!(map_segment_page(
            &mut pages,
            copy_view,
            prototype(3, PAGE_READWRITE),
            frame,
            false
        ));
        assert_eq!(pages.holders[&frame], 2, "the segment's, and each view's");
        assert_eq!(
            decode(pages.entry(write_view)),
            Some((frame, PAGE_READWRITE))
        );
        assert_eq!(
            decode(pages.entry(copy_view)),
            Some((frame, PAGE_WRITECOPY)),
            "a copy view's writes are its own"
        );
        // A copy view's first write takes a copy; the segment's frame stays as it was.
        assert!(vm::copy_on_write(&mut pages, copy_view));
        let (copy, _) = decode(pages.entry(copy_view)).unwrap();
        assert_ne!(copy, frame);
        assert_eq!(pages.holders[&frame], 1, "the copy view let go of it");
    }

    /// A fault whose entry changed meanwhile (another thread's fault mapped the page) gives its
    /// hold back and leaves the entry alone; a race on the frame itself is won by the first.
    #[test]
    fn a_changed_entry_gives_the_hold_back() {
        let mut pages = FakePages::default();
        let mut frames = SectionFrames::empty();
        let va = 0x40_0000;
        let bytes = [1u8; PAGE as usize];
        let first = segment_frame(&mut pages, &mut frames, 0, Some(&bytes))
            .unwrap()
            .unwrap();
        // Another fault read the page too: the frame made first stays the page's.
        let second = segment_frame(&mut pages, &mut frames, 0, Some(&[2u8; PAGE as usize]))
            .unwrap()
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(
            pages.frame_word(first, 0).to_le_bytes()[0],
            1,
            "not filled again"
        );
        let mapped = encode(first, PAGE_READONLY);
        pages.entries.insert(va, mapped);
        assert!(!map_segment_page(
            &mut pages,
            va,
            prototype(0, PAGE_READONLY),
            second,
            false
        ));
        assert_eq!(pages.entry(va), mapped, "left alone");
        assert_eq!(pages.holders[&first], 1, "one hold given back");
    }

    /// Without a frame the fault fails, nothing made; protections other than a writable one pass
    /// through, their guard and cache bits kept.
    #[test]
    fn protections_and_exhaustion() {
        let mut pages = FakePages {
            budget: Some(0),
            ..FakePages::default()
        };
        let mut frames = SectionFrames::empty();
        assert_eq!(
            segment_frame(&mut pages, &mut frames, 0, Some(&[0; PAGE as usize])),
            Err(VmError::NoMemory)
        );
        assert_eq!(frames.made(&pages, 0), None);
        assert_eq!(view_protect(PAGE_READONLY, false), PAGE_READONLY);
        assert_eq!(view_protect(PAGE_WRITECOPY, true), PAGE_WRITECOPY);
        assert_eq!(
            view_protect(vm::PAGE_EXECUTE_READWRITE | vm::PAGE_GUARD, false),
            vm::PAGE_EXECUTE_WRITECOPY | vm::PAGE_GUARD
        );
        assert_eq!(view_protect(PAGE_READWRITE, true), PAGE_READWRITE);
    }

    /// Only the present pages the hardware marked dirty are a view's written pages.
    #[test]
    fn the_dirty_pages_are_the_written_ones() {
        let mut pages = FakePages::default();
        let base = 0x40_0000;
        let frame = PhysAddr::new(0x20_0000);
        pages.entries.insert(base, encode(frame, PAGE_READWRITE));
        pages
            .entries
            .insert(base + PAGE, encode(frame, PAGE_READWRITE) | pte::DIRTY);
        pages
            .entries
            .insert(base + 2 * PAGE, prototype(2, PAGE_READWRITE) | pte::DIRTY);
        pages
            .entries
            .insert(base + 3 * PAGE, encode(frame, PAGE_READWRITE) | pte::DIRTY);
        let dirty: Vec<u32> = dirty_pages(&pages, base, base + 4 * PAGE).collect();
        assert_eq!(dirty, vec![base + PAGE, base + 3 * PAGE]);
    }
}
