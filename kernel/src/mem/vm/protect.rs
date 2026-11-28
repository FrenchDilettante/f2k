//! Protection changes: every committed page of a range given a new protection, a writable one over
//! a frame others hold settled as copy-on-write.

use super::entries::demand_entry;
use super::{committed_entry, encode};
use super::{
    AddressSpace,
    Kind,
    Maximum,
    Pages,
    VmError,
    PAGE,
    PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY,
    PAGE_READWRITE,
    PAGE_WRITECOPY,
};
use crate::mem::phys::PhysAddr;
use crate::mem::pte::{self, backing_payload, backing_tag, encode_backing, soft_protect};

impl AddressSpace {
    /// Give every committed page of the pages `[address, address + size)` covers `protect`. They
    /// must lie in one region and all be committed — a demand-zero page among them takes the new
    /// protection without being mapped. Returns the first page's old protection.
    pub fn protect(
        &mut self,
        pages: &mut impl Pages,
        address: u32,
        size: u32,
        protect: u32,
    ) -> Result<u32, VmError> {
        let (region, start, end) = self.span(address, size)?;
        let mut old = None;
        let mut va = start;
        while va < end {
            let entry = pages.entry(va);
            if !committed_entry(entry) {
                return Err(VmError::InvalidAddress);
            }
            let was = if backing_tag(entry) != 0 {
                soft_protect(entry)
            } else {
                pte::decode(entry).expect("committed above").2
            };
            old.get_or_insert(was);
            va += PAGE;
        }
        let mut va = start;
        while va < end {
            let entry = pages.entry(va);
            if backing_tag(entry) != 0 {
                // A paged-out or view page keeps its backing; it takes the new protection.
                pages.set_entry(
                    va,
                    encode_backing(backing_tag(entry), backing_payload(entry), protect),
                );
            } else {
                match pte::decode(entry) {
                    // Committed but still without a frame: re-protect the entry itself.
                    Some((_, PhysAddr::ZERO, _)) => {
                        pages.set_entry(va, demand_entry(protect));
                    }
                    Some((_, frame, _)) => {
                        let protect = settle(region.kind, pages, frame, protect);
                        pages.set_entry(va, encode(frame, protect) | entry & pte::DIRTY);
                    }
                    None => unreachable!("checked above"),
                }
            }
            va += PAGE;
        }
        Ok(old.unwrap())
    }
}

/// The copy-on-write protection a writable one becomes (its guard and cache bits kept): none for a
/// protection the hardware does not write through.
fn copy_on_write_of(protect: u32) -> Option<u32> {
    let base = match protect & 0xFF {
        PAGE_READWRITE => PAGE_WRITECOPY,
        PAGE_EXECUTE_READWRITE => PAGE_EXECUTE_WRITECOPY,
        _ => return None,
    };
    Some(protect & !0xFF | base)
}

/// The protection a committed page of a `kind` region holding `frame` takes when given `protect`:
/// a writable protection over a frame others hold (a system DLL's page, an image's, the shared data
/// page, a section's frame) is copy-on-write, unless the page is a view's that may write its
/// section ([`Maximum::Write`]). A page already the process's own takes it as given.
pub(super) fn settle(kind: Kind, pages: &impl Pages, frame: PhysAddr, protect: u32) -> u32 {
    match copy_on_write_of(protect) {
        Some(copy) if kind != Kind::Mapped(Maximum::Write) && pages.frame_shared(frame) => copy,
        _ => protect,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::pte::PteKind;
    use crate::mem::testkit::{space, FakePages as Fake};
    use crate::mem::vm::copy_on_write;
    use crate::mem::vm::{decode, PAGE_EXECUTE_READ, PAGE_NOACCESS, PAGE_READONLY};

    /// A page whose frame the kernel shares into every process (a system DLL's, the shared data
    /// page) given a writable protection is copy-on-write instead: the first write copies it, the
    /// kernel's frame untouched. A view's writable page writes its section.
    #[test]
    fn writable_protections_over_shared_frames_copy_on_write() {
        let mut vm = space();
        let mut pages = Fake::default();
        let dll = vm
            .reserve(None, PAGE, PAGE_EXECUTE_WRITECOPY, Kind::Image)
            .unwrap();
        pages.holders.insert(PhysAddr::new(0x0060_0000), 0);
        vm.map_shared(
            &mut pages,
            dll,
            PhysAddr::new(0x0060_0000),
            PAGE_EXECUTE_READ,
        )
        .unwrap();
        assert_eq!(
            vm.protect(&mut pages, dll, PAGE, PAGE_EXECUTE_READWRITE),
            Ok(PAGE_EXECUTE_READ)
        );
        assert_eq!(vm.query(&pages, dll).protect, PAGE_EXECUTE_WRITECOPY);
        assert!(copy_on_write(&mut pages, dll));
        let (copy, protect) = decode(pages.entry(dll)).unwrap();
        assert_ne!(
            copy,
            PhysAddr::new(0x0060_0000),
            "the kernel's frame is not written"
        );
        assert_eq!(protect, PAGE_EXECUTE_READWRITE);
        // Its own now: a further protection is what it says.
        vm.protect(&mut pages, dll, PAGE, PAGE_READWRITE).unwrap();
        assert_eq!(vm.query(&pages, dll).protect, PAGE_READWRITE);

        let view = vm
            .reserve(None, PAGE, PAGE_READWRITE, Kind::Mapped(Maximum::Write))
            .unwrap();
        pages.holders.insert(PhysAddr::new(0x0061_0000), 0);
        vm.map_shared(&mut pages, view, PhysAddr::new(0x0061_0000), PAGE_READONLY)
            .unwrap();
        vm.protect(&mut pages, view, PAGE, PAGE_READWRITE).unwrap();
        assert_eq!(vm.query(&pages, view).protect, PAGE_READWRITE);
    }

    /// A protect over demand-zero pages rewrites their entries with the new protection without
    /// mapping them, and reports the old one; a protect over an uncommitted page still fails.
    #[test]
    fn a_protect_over_demand_zero_pages_rewrites_the_entries() {
        let mut vm = space();
        let mut pages = Fake::default();
        let base = vm
            .reserve(None, 0x4000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit_demand(&mut pages, base, 0x2000, PAGE_READWRITE)
            .unwrap();
        assert_eq!(
            vm.protect(&mut pages, base, 0x2000, PAGE_READONLY),
            Ok(PAGE_READWRITE)
        );
        for page in 0..2 {
            let entry = pages.entry(base + page * PAGE);
            assert_eq!(pte::classify(entry), PteKind::DemandZero);
            assert_eq!(pte::decode(entry).unwrap().2, PAGE_READONLY);
        }
        assert_eq!(vm.query(&pages, base).protect, PAGE_READONLY);
        assert_eq!(vm.query(&pages, base).size, 0x2000);
        assert_eq!(
            vm.protect(&mut pages, base + 0x2000, PAGE, PAGE_NOACCESS),
            Err(VmError::InvalidAddress),
            "the reserved page is not committed"
        );
    }

    /// The capture's transition chain at the region table: each protect over committed pages
    /// reports the first page's old protection and rewrites every entry — a frameless demand page
    /// re-protected in place, a mapped page keeping its frame and contents through a no-access —
    /// and a protect whose range touches an uncommitted page fails whole, changing nothing.
    #[test]
    fn a_protect_transition_chain_reports_each_old_protection() {
        let mut vm = space();
        let mut pages = Fake::default();
        let base = vm
            .reserve(None, 0x4000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit_demand(&mut pages, base, 0x4000, PAGE_READONLY)
            .unwrap();
        assert_eq!(
            vm.protect(&mut pages, base, 0x4000, PAGE_READWRITE),
            Ok(PAGE_READONLY)
        );
        assert_eq!(
            vm.protect(&mut pages, base, 0x4000, PAGE_NOACCESS),
            Ok(PAGE_READWRITE)
        );
        assert_eq!(vm.query(&pages, base).protect, PAGE_NOACCESS);
        assert_eq!(
            vm.protect(&mut pages, base, 0x4000, PAGE_EXECUTE_READ),
            Ok(PAGE_NOACCESS)
        );
        assert_eq!(
            vm.protect(&mut pages, base, 0x4000, 0x40),
            Ok(PAGE_EXECUTE_READ)
        );
        assert_eq!(vm.query(&pages, base).protect, PAGE_EXECUTE_READWRITE);
        assert_eq!(
            vm.protect(&mut pages, base, 0x4000, PAGE_READWRITE),
            Ok(0x40)
        );
        assert_eq!(vm.query(&pages, base).protect, PAGE_READWRITE);
        // The entries were rewritten each time, still demand-zero (no frame taken).
        for page in 0..4 {
            let entry = pages.entry(base + page * PAGE);
            assert_eq!(pte::classify(entry), PteKind::DemandZero, "page {page}");
            assert_eq!(pte::decode(entry).unwrap().2, PAGE_READWRITE);
        }

        // A mapped page keeps its frame and contents through the transitions.
        let mapped = vm
            .reserve(None, 0x2000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit(&mut pages, mapped, 0x2000, PAGE_READWRITE)
            .unwrap();
        let frame = vm.frame_at(&pages, mapped).unwrap();
        pages.set_frame_word(frame, 0, 9);
        assert_eq!(
            vm.protect(&mut pages, mapped, 0x2000, PAGE_NOACCESS),
            Ok(PAGE_READWRITE)
        );
        assert_eq!(vm.frame_at(&pages, mapped), Some(frame), "still its frame");
        assert_eq!(pages.frame_word(frame, 0), 9, "contents kept");
        assert_eq!(vm.query(&pages, mapped).protect, PAGE_NOACCESS);

        // A range touching an uncommitted page fails whole: the committed pages keep their
        // protection and entries.
        assert_eq!(
            vm.protect(&mut pages, base, 0x6000, PAGE_READONLY),
            Err(VmError::InvalidAddress),
            "past the region"
        );
        let half = vm
            .reserve(None, 0x4000, PAGE_READWRITE, Kind::Private)
            .unwrap();
        vm.commit_demand(&mut pages, half, 0x2000, PAGE_READWRITE)
            .unwrap();
        assert_eq!(
            vm.protect(&mut pages, half, 0x4000, PAGE_READONLY),
            Err(VmError::InvalidAddress),
            "the reserved half is not committed"
        );
        assert_eq!(vm.query(&pages, half).protect, PAGE_READWRITE);
        assert_eq!(pte::decode(pages.entry(half)).unwrap().2, PAGE_READWRITE);
    }
}
