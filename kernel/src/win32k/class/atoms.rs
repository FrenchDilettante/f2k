//! The global string-atom table class names (and registered names) live in.

use super::*;

/// How many string atoms the table holds.
const ATOM_TABLE: usize = 256;

/// The longest atom name, in UTF-16 units.
pub const MAX_ATOM_NAME: usize = 128;

/// The first global string atom.
pub(super) const FIRST_STRING_ATOM: Atom = 0xC000;

#[derive(Clone, Copy)]
struct AtomEntry {
    live: bool,
    pinned: bool,
    atom: Atom,
    len: u16,
    units: [u16; MAX_ATOM_NAME],
}

impl AtomEntry {
    const EMPTY: Self = AtomEntry {
        live: false,
        pinned: false,
        atom: 0,
        len: 0,
        units: [0; MAX_ATOM_NAME],
    };
}

/// The global string-atom table: names and their atoms in 0xC000..=0xFFFF, with a pin flag each
/// and the pinned range, whose atoms are never deleted.
pub(super) struct Atoms {
    entries: [AtomEntry; ATOM_TABLE],
    pub(super) next: Atom,
    pinned_first: Atom,
    pinned_last: Atom,
}

impl Atoms {
    /// Write an empty table at `atoms`, entry by entry (by value it would pass through the stack,
    /// which is smaller than it).
    ///
    /// # Safety
    ///
    /// `atoms` is valid for writes and aligned; its previous contents are overwritten, not
    /// dropped.
    pub(super) unsafe fn write_empty(atoms: *mut Atoms) {
        use core::ptr::addr_of_mut;
        // SAFETY: the caller's contract; every field is written, the entries one by one.
        unsafe {
            let entries = addr_of_mut!((*atoms).entries) as *mut AtomEntry;
            for index in 0..ATOM_TABLE {
                entries.add(index).write(AtomEntry::EMPTY);
            }
            addr_of_mut!((*atoms).next).write(FIRST_STRING_ATOM);
            addr_of_mut!((*atoms).pinned_first).write(1);
            addr_of_mut!((*atoms).pinned_last).write(0);
        }
    }

    /// The pinned range, whose atoms are never deleted: none at boot, set when the atoms that must
    /// survive teardown are registered.
    pub fn set_pinned_range(&mut self, first: Atom, last: Atom) {
        self.pinned_first = first;
        self.pinned_last = last;
    }

    /// Add `name`, pinned when `pin` asks: the atom it already has, or a fresh one in
    /// 0xC000..=0xFFFF; 0 when the table is full or the name does not fit.
    pub(super) fn add(&mut self, name: &[u16], pin: bool) -> Atom {
        if name.len() > MAX_ATOM_NAME {
            return 0;
        }
        let found = self.find(name);
        if found != 0 {
            if pin {
                self.pin(found);
            }
            return found;
        }
        if self.next == 0 {
            return 0; // exhausted: the numbering ran past 0xFFFF
        }
        let Some(slot) = self.entries.iter_mut().find(|e| !e.live) else {
            return 0;
        };
        let atom = self.next;
        self.next = if atom == 0xFFFF { 0 } else { atom + 1 };
        slot.live = true;
        slot.pinned = pin;
        slot.atom = atom;
        slot.len = name.len() as u16;
        slot.units[..name.len()].copy_from_slice(name);
        atom
    }

    /// [`Atoms::find_folded`]: a class registered as "Button" is created as "BUTTON".
    pub(super) fn find(&self, name: &[u16]) -> Atom {
        self.find_folded(name)
    }

    /// The atom `name` has, its ASCII letters matched without regard to case, as every atom table
    /// matches them ([`rtl::text::same_atom_name`]); 0 when the table has none.
    pub(super) fn find_folded(&self, name: &[u16]) -> Atom {
        self.entries
            .iter()
            .find(|e| {
                e.live
                    && e.len as usize == name.len()
                    && rtl::text::same_atom_name(
                        e.units[..name.len()].iter().copied(),
                        name.iter().copied(),
                    )
            })
            .map_or(0, |e| e.atom)
    }

    /// Delete `atom`: 0 on success, the atom itself when it cannot be deleted. Atoms in the
    /// pinned range are never deleted (and answer 0).
    pub(super) fn delete(&mut self, atom: Atom) -> Atom {
        if atom >= self.pinned_first && atom <= self.pinned_last {
            return 0;
        }
        let Some(entry) = self.entries.iter_mut().find(|e| e.live && e.atom == atom) else {
            return atom;
        };
        entry.live = false;
        0
    }

    /// `atom`'s name into `out` (no terminator), the units written; 0 when `atom` has none.
    pub(super) fn name(&self, atom: Atom, out: &mut [u16]) -> usize {
        let Some(entry) = self.entries.iter().find(|e| e.live && e.atom == atom) else {
            return 0;
        };
        let len = entry.len as usize;
        let written = len.min(out.len());
        out[..written].copy_from_slice(&entry.units[..written]);
        written
    }

    pub(super) fn contains(&self, atom: Atom) -> bool {
        self.entries.iter().any(|e| e.live && e.atom == atom)
    }

    pub(super) fn pin(&mut self, atom: Atom) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.live && e.atom == atom) {
            entry.pinned = true;
        }
    }

    pub(super) fn is_pinned(&self, atom: Atom) -> bool {
        self.entries
            .iter()
            .any(|e| e.live && e.atom == atom && e.pinned)
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::win32k::class::testkit::*;

    /// The atom table's return conventions: add and find answer 0 on failure, delete answers 0 on
    /// success and the atom itself on failure, and pinned-range atoms are never deleted. The
    /// name query answers the units written, 0 for an atom with no name.
    #[test]
    fn the_atom_wrappers_follow_their_return_conventions() {
        let registry = registry();
        let foo = wide("Foo");
        let atom = registry.atoms.add(&foo, false);
        assert!(atom >= 0xC000, "a global string atom");
        assert_eq!(registry.atoms.find(&foo), atom);
        assert!(!registry.atoms.is_pinned(atom), "added unpinned");
        let mut out = [0u16; 8];
        assert_eq!(registry.atoms.name(atom, &mut out), 3);
        assert_eq!(&out[..3], &foo[..]);
        assert_eq!(registry.atoms.name(0x1234, &mut out), 0, "no such atom");
        // Delete: 0 on success, the atom itself on failure.
        assert_eq!(registry.atoms.delete(atom), 0);
        assert_eq!(registry.atoms.find(&foo), 0);
        assert_eq!(
            registry.atoms.delete(atom),
            atom,
            "inverted return on failure"
        );
        // Pin on add, and the pinned range's guard.
        let bar = wide("Bar");
        let pinned = registry.atoms.add(&bar, true);
        assert!(registry.atoms.is_pinned(pinned));
        registry.atoms.set_pinned_range(pinned, pinned);
        assert_eq!(registry.atoms.delete(pinned), 0, "pinned: answered 0...");
        assert!(registry.atoms.contains(pinned), "...but not deleted");
        registry.atoms.set_pinned_range(1, 0);
        assert_eq!(registry.atoms.delete(pinned), 0);
        assert!(!registry.atoms.contains(pinned));
        // A name too long for the table answers 0.
        let long = vec![b'a' as u16; MAX_ATOM_NAME + 1];
        assert_eq!(registry.atoms.add(&long, false), 0);
    }
}
