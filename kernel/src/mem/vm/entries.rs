//! The user page-table entries the address space writes: a committed page's frame and protection
//! encoded and decoded, and the single-entry steps the fault and page-out paths take (a
//! copy-on-write sever, a demand-zero map, a guard fired, a page softened or named in the paging
//! file).

use super::{
    page_down,
    Pages,
    PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY,
    PAGE_GUARD,
    PAGE_NOACCESS,
    PAGE_NOCACHE,
    PAGE_READONLY,
    PAGE_READWRITE,
    PAGE_WRITECOPY,
    USER_HIGH,
};
use crate::mem::phys::PhysAddr;
use crate::mem::pte::{
    self,
    backing_tag,
    encode_backing,
    frame_field,
    frame_of,
    index_bits,
    index_field,
    protection_of_index,
    EntryWord,
    PteKind,
    COMMITTED,
    FRAME_MASK,
    GUARD,
    PRESENT,
    USER,
    WRITE,
};

/// Whether the entry says the page is committed: a hard committed entry, or a soft backing one (a
/// view's page is committed with its view; a paged-out private page keeps its commit charge).
pub fn committed_entry(entry: EntryWord) -> bool {
    pte::committed(entry) || backing_tag(entry) != 0
}

/// Whether a protection is one a program may pass: one base protection, optionally guarded or
/// uncached (a guarded no-access page is not one).
pub fn valid_protect(protect: u32) -> bool {
    let base = protect & 0xFF;
    base.is_power_of_two()
        && protect & !(0xFF | PAGE_GUARD | PAGE_NOCACHE) == 0
        && !(base == PAGE_NOACCESS && protect & PAGE_GUARD != 0)
}

/// Whether a base protection lets the hardware write: a copy-on-write page does not, its first
/// write faulting into the copy.
fn writable(base: u32) -> bool {
    matches!(base, PAGE_READWRITE | PAGE_EXECUTE_READWRITE)
}

/// The protection a copy-on-write page takes once written: none for any other.
fn written(base: u32) -> Option<u32> {
    match base {
        PAGE_WRITECOPY => Some(PAGE_READWRITE),
        PAGE_EXECUTE_WRITECOPY => Some(PAGE_EXECUTE_READWRITE),
        _ => None,
    }
}

/// The entry for a committed page of `frame` with `protect`.
pub fn encode(frame: PhysAddr, protect: u32) -> EntryWord {
    let base = protect & 0xFF;
    let index = index_field(base);
    let frame = frame_field(frame);
    if base == PAGE_NOACCESS || protect & PAGE_GUARD != 0 {
        let guard = if protect & PAGE_GUARD != 0 { GUARD } else { 0 };
        frame | COMMITTED | guard | index
    } else {
        frame | PRESENT | USER | if writable(base) { WRITE } else { 0 } | index
    }
}

/// A committed page's frame and protection, from its entry; none for an uncommitted page.
pub fn decode(entry: EntryWord) -> Option<(PhysAddr, u32)> {
    let index = index_bits(entry);
    if entry & PRESENT != 0 {
        let protect = match index {
            0 if entry & WRITE != 0 => PAGE_READWRITE,
            0 => PAGE_READONLY,
            index => protection_of_index(index),
        };
        Some((frame_of(entry), protect))
    } else if entry & COMMITTED != 0 {
        let guard = if entry & GUARD != 0 { PAGE_GUARD } else { 0 };
        Some((frame_of(entry), protection_of_index(index) | guard))
    } else {
        None
    }
}

/// Whether an entry names a frame the process owns (the teardown's question): a present page, or a
/// committed one it may not touch — a demand-zero page is committed but names no frame until its
/// first touch.
pub fn names_frame(entry: EntryWord) -> bool {
    (entry & PRESENT != 0 || entry & COMMITTED != 0) && entry & FRAME_MASK != 0
}

/// Resolve a write fault on the present copy-on-write page at `va`: its frame made the page's own
/// (copied when other holders still map it, kept when it is the page's alone) and the page
/// read-write. False for any other page (the fault stands), or when no frame is left for the copy.
pub fn copy_on_write(pages: &mut impl Pages, va: u32) -> bool {
    if va >= USER_HIGH {
        return false;
    }
    let page = page_down(va);
    let entry = pages.entry(page);
    let Some((frame, protect)) = decode(entry) else {
        return false;
    };
    let Some(now) = written(protect & 0xFF).filter(|_| entry & PRESENT != 0) else {
        return false;
    };
    let frame = if pages.frame_shared(frame) {
        let Some(copy) = pages.zeroed_frame() else {
            return false;
        };
        pages.copy_frame(frame, copy);
        pages.free_frame(frame);
        copy
    } else {
        frame
    };
    // The fault handler's fast path lands here without the dispatch (user/seh.rs) that notes the
    // fault, so the sever notes itself (the counts are read for nonzero, not exact).
    #[cfg(target_arch = "x86")]
    crate::mem::faultstats::note_fault(entry, true, true);
    pages.set_entry(page, encode(frame, now | protect & !0xFF));
    true
}

/// The entry of a committed page with no frame yet (a demand page) under `protect`, guarded when
/// it asks: its first touch faults a zeroed frame in (or fires the guard).
pub(super) fn demand_entry(protect: u32) -> EntryWord {
    if protect & PAGE_GUARD != 0 {
        pte::encode(PteKind::Guard, PhysAddr::ZERO, protect)
    } else {
        pte::encode(PteKind::DemandZero, PhysAddr::ZERO, protect)
    }
}

/// Map the demand-zero page at `page` to a fresh zeroed frame, present with `protect` (a committed
/// page's first touch). False when no frame is left, the entry as it was.
pub fn map_demand_zero(pages: &mut impl Pages, page: u32, protect: u32) -> bool {
    let Some(frame) = pages.zeroed_frame() else {
        return false;
    };
    pages.set_entry(page, encode(frame, protect));
    true
}

/// Map the page at `page` present to the `frame` its entry names, with `protect`: a page back from
/// a backing list (no I/O), or just filled from its backing (a page-in's last step).
pub fn map_named_frame(pages: &mut impl Pages, page: u32, frame: PhysAddr, protect: u32) {
    pages.set_entry(page, encode(frame, protect));
}

/// Soften the entry at `va` to a transition one (frame in the payload, protection in the index
/// bits) while its frame sits on a backing list; a fault maps it back ([`map_named_frame`], no
/// I/O).
pub fn soften_to_transition(pages: &mut impl Pages, va: u32, frame: PhysAddr, protect: u32) {
    pages.set_entry(
        page_down(va),
        encode_backing(pte::TRANSITION, frame_field(frame), protect),
    );
}

/// Rewrite the entry at `va` to a paging-file one naming `slot` (counted from one), its frame free:
/// the page-out's last step; a fault reads the slot back.
pub fn name_page_file(pages: &mut impl Pages, va: u32, slot: u32, protect: u32) {
    pages.set_entry(
        page_down(va),
        encode_backing(pte::PAGE_FILE, pte::slot_field(slot), protect),
    );
}

/// Fire the guard page at `va`, if it is one: it keeps its protection and frame, without the guard
/// flag (the access then raises STATUS_GUARD_PAGE_VIOLATION once, unless it grows a stack). A guard
/// page without a frame yet stays committed and unmapped: the retried access faults one in.
pub fn fire_guard(pages: &mut impl Pages, va: u32) -> bool {
    if va >= USER_HIGH {
        return false;
    }
    let page = page_down(va);
    match decode(pages.entry(page)) {
        Some((frame, protect)) if protect & PAGE_GUARD != 0 => {
            let protect = protect & !PAGE_GUARD;
            let entry = if frame != PhysAddr::ZERO {
                encode(frame, protect)
            } else {
                demand_entry(protect)
            };
            pages.set_entry(page, entry);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::pte::{backing_payload, soft_protect};
    use crate::mem::testkit::{space, FakePages as Fake};
    use crate::mem::vm::{
        Kind,
        Maximum,
        SectionFrames,
        VmError,
        PAGE,
        PAGE_EXECUTE,
        PAGE_EXECUTE_READ,
    };

    /// A guard page fires once, keeping its base protection and frame.
    #[test]
    fn a_guard_page_fires_once() {
        let mut pages = Fake::default();
        pages.set_entry(
            0x1_0000,
            encode(PhysAddr::new(0x20_0000), PAGE_READWRITE | PAGE_GUARD),
        );
        assert!(fire_guard(&mut pages, 0x1_0123));
        assert_eq!(
            decode(pages.entry(0x1_0000)),
            Some((PhysAddr::new(0x20_0000), PAGE_READWRITE))
        );
        assert!(!fire_guard(&mut pages, 0x1_0000));
        assert!(!fire_guard(&mut pages, 0x2_0000));
    }

    /// A guard page committed without a frame of its own (a demand commit's guard entry) fires
    /// too: the guard flag goes, the page stays committed and unmapped — its retried access
    /// faults a zeroed frame in — and it does not fire again.
    #[test]
    fn a_frameless_guard_page_fires_once_into_a_demand_page() {
        let mut pages = Fake::default();
        pages.set_entry(
            0x1_0000,
            pte::encode(
                PteKind::Guard,
                PhysAddr::new(0),
                PAGE_READWRITE | PAGE_GUARD,
            ),
        );
        assert!(fire_guard(&mut pages, 0x1_0123));
        let entry = pages.entry(0x1_0000);
        assert_eq!(pte::classify(entry), PteKind::DemandZero);
        assert_eq!(pte::decode(entry).unwrap().2, PAGE_READWRITE);
        assert!(!fire_guard(&mut pages, 0x1_0000));
    }

    /// Protections: the entry keeps the exact protection, a no-access or guard page keeps its frame
    /// without being present, and a protect over an uncommitted page fails.
    #[test]
    fn protections_round_trip_through_the_entries() {
        for protect in [
            PAGE_READONLY,
            PAGE_READWRITE,
            PAGE_WRITECOPY,
            PAGE_EXECUTE,
            PAGE_EXECUTE_READ,
            PAGE_EXECUTE_READWRITE,
            PAGE_EXECUTE_WRITECOPY,
            PAGE_NOACCESS,
            PAGE_READWRITE | PAGE_GUARD,
        ] {
            assert_eq!(
                decode(encode(PhysAddr::new(0x0050_0000), protect)),
                Some((PhysAddr::new(0x0050_0000), protect)),
                "{protect:#x}"
            );
            assert!(
                names_frame(encode(PhysAddr::new(0x0050_0000), protect)),
                "{protect:#x}"
            );
        }
        assert_eq!(
            encode(PhysAddr::new(0x0050_0000), PAGE_NOACCESS) & PRESENT,
            0
        );
        assert_eq!(
            encode(PhysAddr::new(0x0050_0000), PAGE_READWRITE | PAGE_GUARD) & PRESENT,
            0
        );
        // Copy-on-write pages are read-only to the hardware.
        assert_eq!(
            encode(PhysAddr::new(0x0050_0000), PAGE_WRITECOPY) & WRITE,
            0
        );
        assert_eq!(
            encode(PhysAddr::new(0x0050_0000), PAGE_EXECUTE_WRITECOPY) & WRITE,
            0
        );
        assert_ne!(
            encode(PhysAddr::new(0x0050_0000), PAGE_READWRITE) & WRITE,
            0
        );
        assert_eq!(
            decode(0x0050_0000 | PRESENT | WRITE | USER),
            Some((PhysAddr::new(0x0050_0000), PAGE_READWRITE)),
            "an entry without a recorded protection"
        );
        assert_eq!(
            decode(0x0050_0000 | PRESENT | USER),
            Some((PhysAddr::new(0x0050_0000), PAGE_READONLY))
        );
        assert_eq!(decode(0), None);
        assert!(!names_frame(0));

        let mut vm = space();
        let mut pages = Fake::default();
        let base = vm
            .reserve(None, 0x4000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit(&mut pages, base, 0x2000, PAGE_READWRITE).unwrap();
        assert_eq!(
            vm.protect(&mut pages, base, 0x1000, PAGE_READONLY),
            Ok(PAGE_READWRITE)
        );
        assert_eq!(vm.query(&pages, base).protect, PAGE_READONLY);
        assert_eq!(vm.query(&pages, base).size, 0x1000);
        assert_eq!(
            vm.protect(&mut pages, base, 0x3000, PAGE_READONLY),
            Err(VmError::InvalidAddress),
            "past the committed range"
        );
        assert!(valid_protect(PAGE_READWRITE | PAGE_GUARD));
        assert!(
            !valid_protect(0x3) && !valid_protect(0) && !valid_protect(PAGE_NOACCESS | PAGE_GUARD)
        );
    }

    /// A copy-on-write page is read-only to the hardware; its first write turns it read-write — on
    /// its own frame when no one else holds it, on a copy when a section still maps the frame.
    #[test]
    fn copy_on_write_makes_the_page_its_own() {
        let mut vm = space();
        let mut pages = Fake::default();

        // Alone: the frame stays, the protection turns.
        let image = vm
            .reserve(None, PAGE, PAGE_EXECUTE_WRITECOPY, Kind::Image)
            .unwrap();
        vm.map_frame(
            &mut pages,
            image,
            PhysAddr::new(0x0050_0000),
            PAGE_WRITECOPY,
        )
        .unwrap();
        assert!(copy_on_write(&mut pages, image + 0x10));
        assert_eq!(
            decode(pages.entry(image)),
            Some((PhysAddr::new(0x0050_0000), PAGE_READWRITE))
        );
        assert!(
            !copy_on_write(&mut pages, image),
            "a read-write page is not copy-on-write"
        );

        // Shared: a copy of the contents, the original left to its other holder.
        let mut section = SectionFrames::empty();
        let frame = section.frame(&mut pages, 0, |_| ()).unwrap();
        pages.set_frame_word(frame, 0, 77);
        let view = vm
            .reserve(None, PAGE, PAGE_READWRITE, Kind::Mapped(Maximum::Write))
            .unwrap();
        vm.map_shared(&mut pages, view, frame, PAGE_WRITECOPY)
            .unwrap();
        assert!(copy_on_write(&mut pages, view));
        let (copy, protect) = decode(pages.entry(view)).unwrap();
        assert_ne!(copy, frame);
        assert_eq!((protect, pages.frame_word(copy, 0)), (PAGE_READWRITE, 77));
        assert!(
            !pages.frame_shared(frame),
            "the view let go of the section's frame"
        );
        assert!(!pages.freed.contains(&frame));
    }

    /// The hardware's accessed and dirty bits (bits 5-6) on a present entry are not backing
    /// tags: a present page the CPU has touched still reads as present with no tag, and stays
    /// committed — only a non-present entry carries a tag.
    #[test]
    fn a_present_entry_with_the_hardware_bits_set_reads_as_present() {
        use crate::mem::pte::{self, PteKind};
        for hardware_bits in [0x20, 0x40, 0x60] {
            let entry = encode(PhysAddr::new(0x0070_0000), PAGE_READWRITE) | hardware_bits;
            assert_ne!(entry & PRESENT, 0);
            assert_eq!(backing_tag(entry), 0, "no tag on a present entry");
            assert!(committed_entry(entry));
            assert_eq!(pte::classify(entry), PteKind::Present);
            assert_eq!(
                pte::decode(entry),
                Some((PteKind::Present, PhysAddr::new(0x0070_0000), PAGE_READWRITE))
            );
        }
    }

    /// The page-out's entry steps: softening a present page to a transition one names its frame
    /// and keeps its protection (a fault on it resolves to a transition page), and naming a
    /// paging-file slot rewrites it to a PageFile one (a fault resolves to the slot) — both on
    /// the page holding the address, and both still committed.
    #[test]
    fn the_page_out_entry_steps_write_soft_entries() {
        use crate::mem::fault::{self, Resolution};
        let mut pages = Fake::default();
        let page = 0x0040_0000;
        pages.set_entry(page, encode(PhysAddr::new(0x0070_0000), PAGE_READWRITE));
        soften_to_transition(
            &mut pages,
            page + 0x10,
            PhysAddr::new(0x0070_0000),
            PAGE_READWRITE,
        );
        let entry = pages.entry(page);
        assert_eq!(backing_tag(entry), pte::TRANSITION);
        assert_eq!(backing_payload(entry), 0x0070_0000);
        assert_eq!(soft_protect(entry), PAGE_READWRITE);
        assert!(committed_entry(entry));
        assert_eq!(
            fault::resolve(entry, false, true),
            Resolution::Transition,
            "a read fault resolves the named frame back in"
        );
        name_page_file(&mut pages, page + 0x20, 9, PAGE_READONLY);
        let entry = pages.entry(page);
        assert_eq!(
            entry,
            encode_backing(pte::PAGE_FILE, 9 << 12, PAGE_READONLY)
        );
        assert_eq!(fault::resolve(entry, false, true), Resolution::PageFile);
        assert_eq!(
            fault::resolve(entry, true, true),
            Resolution::Raise,
            "a write to a read-only slot stands"
        );
        // A write to a read-write slot resolves the slot too.
        name_page_file(&mut pages, page, 3, PAGE_READWRITE);
        assert_eq!(
            fault::resolve(pages.entry(page), true, true),
            Resolution::PageFile
        );
    }
}
