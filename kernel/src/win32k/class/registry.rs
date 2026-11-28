//! The window-class registry: its lists and the five-pass lookup, and the names its atoms stand
//! for.

use super::*;
use crate::slots::Slots;
use crate::win32k::process::{ClassList, W32Processes};

/// Which list a class sits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum List {
    System,
    Private(Owner),
    Public(Owner),
}

/// The window-class registry: the atom table, the cursor/icon handle table, the class pool with
/// the system list. Every process's private and public lists are its window manager record's
/// ([`W32Processes`]), as Windows 2000 keeps them in its PROCESSINFO.
pub struct Registry {
    pub(super) atoms: Atoms,
    /// The cursor and icon records ([`crate::win32k::icon`]), which classes hold locked.
    pub cursors: CursorTable,
    pub(super) classes: ClassPool,
    pub(super) system: Option<ClassId>,
    /// The per-process records holding the class lists, changed under the window manager's lock.
    pub(super) processes: &'static W32Processes,
}

impl Registry {
    /// Write an empty registry at `registry`, field by field (by value it would pass through the
    /// stack, which is smaller than it).
    ///
    /// # Safety
    ///
    /// `registry` is valid for writes, aligned, and the records' final address; its previous
    /// contents are overwritten, not dropped.
    pub unsafe fn write_empty(registry: *mut Registry) {
        use core::ptr::addr_of_mut;
        // SAFETY: the caller's contract; every field is written.
        unsafe {
            Atoms::write_empty(addr_of_mut!((*registry).atoms));
            CursorTable::write_empty(addr_of_mut!((*registry).cursors));
            addr_of_mut!((*registry).system).write(None);
            addr_of_mut!((*registry).classes).write(ClassPool {
                slots: Slots::new(),
            });
            addr_of_mut!((*registry).processes).write(crate::win32k::process::processes());
        }
    }

    // --- The lists

    pub(super) fn list_head(&self, list: List) -> Option<ClassId> {
        match list {
            List::System => self.system,
            List::Private(owner) => self.processes.classes(owner, ClassList::Private),
            List::Public(owner) => self.processes.classes(owner, ClassList::Public),
        }
    }

    pub(super) fn set_list_head(&mut self, list: List, head: Option<ClassId>) {
        match list {
            List::System => self.system = head,
            List::Private(owner) => self.processes.set_classes(owner, ClassList::Private, head),
            List::Public(owner) => self.processes.set_classes(owner, ClassList::Public, head),
        }
    }

    /// Unlink `id` from `list`.
    pub(super) fn unlink(&mut self, list: List, id: ClassId) {
        let mut previous = None;
        let mut cursor = self.list_head(list);
        while let Some(current) = cursor {
            if current == id {
                let next = self.classes.at(current).next;
                match previous {
                    None => self.set_list_head(list, next),
                    Some(previous) => self.classes.at_mut(previous).next = next,
                }
                return;
            }
            previous = Some(current);
            cursor = self.classes.at(current).next;
        }
    }

    /// One lookup pass over `list`: the class of `atom` whose module matches `module` (any module
    /// for none; only the high word of the handle is compared), skipping classes awaiting a 16-bit
    /// destroy. None for atom 0 or no match.
    pub(super) fn inner(&self, atom: Atom, list: List, module: Option<u32>) -> Option<ClassId> {
        if atom == 0 {
            return None;
        }
        let mut cursor = self.list_head(list);
        while let Some(id) = cursor {
            let class = self.classes.at(id);
            if class.atom == atom
                && module.is_none_or(|m| hi_word(class.module) == hi_word(m))
                && !class.flags.wow_defer_destroy
            {
                return Some(id);
            }
            cursor = class.next;
        }
        None
    }

    /// The class of `atom` for the process `owner` looking it up as `module`, in the five passes:
    /// the private list under the caller's module, the public list under any, both again under
    /// the user32 module, then the system list. First hit wins.
    pub fn class_ptr(&self, atom: Atom, owner: Owner, module: u32) -> Option<ClassId> {
        self.inner(atom, List::Private(owner), Some(module))
            .or_else(|| self.inner(atom, List::Public(owner), None))
            .or_else(|| self.inner(atom, List::Private(owner), Some(CLIENT_MODULE)))
            .or_else(|| self.inner(atom, List::Public(owner), Some(CLIENT_MODULE)))
            .or_else(|| self.inner(atom, List::System, None))
    }

    /// The atom a class name resolves to, as every lookup resolves it (0 names no class). The
    /// window side's creation names its class through this.
    pub fn atom_of(&self, name: Name) -> Atom {
        name.atom(&self.atoms)
    }

    /// The atom of the class `id`: a string atom, or the integer atom it was registered with.
    pub fn atom(&self, id: ClassId) -> Atom {
        self.classes.at(id).atom
    }

    /// The name of the class `id` into `out` (no terminator), GetClassName's text: the string the
    /// atom names in the atom table, '#' and the decimal digits for an integer atom. The answer is
    /// the units written, the name cut at `out`'s length.
    pub fn class_name(&self, id: ClassId, out: &mut [u16]) -> usize {
        let class = self.classes.at(id);
        if self.atoms.contains(class.atom) {
            return self.atoms.name(class.atom, out);
        }
        // The ANSI copy holds the integer form already: '#' and ASCII digits.
        let ansi = &class.ansi_name[..class.ansi_len as usize];
        rtl::cstr::ascii_into(out, ansi)
    }

    /// The atom of a registered name (RegisterClipboardFormat's and RegisterWindowMessage's, which
    /// on Windows 2000 share the class names' atom table): the atom `name` already has (case
    /// folded), or a fresh pinned one (a registered name is never deleted); 0 when the name is
    /// empty or the table cannot take it.
    pub fn register_name(&mut self, name: &[u16]) -> Atom {
        if name.is_empty() {
            return 0;
        }
        match self.atoms.find_folded(name) {
            0 => self.atoms.add(name, true),
            found => found,
        }
    }

    /// The name the string atom `atom` stands for into `out` (no terminator), as
    /// GetClipboardFormatName gives it: the units written, the name cut at `out`'s length; 0 for
    /// an atom the table has no name for.
    pub fn atom_name(&self, atom: Atom, out: &mut [u16]) -> usize {
        self.atoms.name(atom, out)
    }
}

/// The high word of a handle-sized value: the part module handles are compared by.
fn hi_word(value: u32) -> u16 {
    (value >> 16) as u16
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;
    use rtl::user::CS_GLOBALCLASS;

    use super::*;
    use crate::win32k::class::testkit::*;

    /// The public name-to-atom lookup resolves a name as every lookup does: a registered string
    /// to its atom, an unknown string to 0, an integer atom to itself.
    #[test]
    fn names_resolve_to_atoms_as_lookups_do() {
        let registry = registry();
        let atom = register(registry, Name::Text(&wide("Foo")), &wnd_class(), compat40()).unwrap();
        assert_eq!(registry.atom_of(Name::Text(&wide("Foo"))), atom);
        assert_eq!(registry.atom_of(Name::Text(&wide("Nope"))), 0);
        assert_eq!(registry.atom_of(Name::Atom(0x8002)), 0x8002);
        assert_eq!(registry.atom_of(Name::Atom(0)), 0);
    }

    /// GetClassName's text: a string class's name from the atom table, an integer atom's '#' and
    /// digits, an integer atom that names a string atom its string; cut at the buffer's length.
    #[test]
    fn the_class_name_is_the_atoms_name_or_its_number() {
        let registry = registry();
        let wc = wnd_class();
        let foo = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let dialog = register(registry, Name::Atom(0x8002), &wc, compat40()).unwrap();
        let name = |registry: &Registry, atom, len| {
            let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
            let mut out = vec![0u16; len];
            let written = registry.class_name(id, &mut out);
            String::from_utf16(&out[..written]).unwrap()
        };
        assert_eq!(name(registry, foo, 16), "Foo");
        assert_eq!(name(registry, foo, 2), "Fo");
        assert_eq!(name(registry, dialog, 16), "#32770");
        assert_eq!(name(registry, dialog, 3), "#32");
        let mut other = wnd_class();
        other.instance = OTHER_HIGH_WORD;
        let again = register(registry, Name::Atom(foo), &other, compat40()).unwrap();
        let id = registry.class_ptr(again, OWNER, OTHER_HIGH_WORD).unwrap();
        let mut out = [0u16; 8];
        assert_eq!(
            registry.class_name(id, &mut out),
            3,
            "the string atom's own name"
        );
    }

    /// Module handles match by high word only: a class registered under 0x0040_0000 is found
    /// from 0x0040_9ABC.
    #[test]
    fn lookups_match_the_module_by_high_word() {
        let registry = registry();
        let wc = wnd_class();
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        assert!(registry.class_ptr(atom, OWNER, SAME_HIGH_WORD).is_some());
        assert!(registry.class_ptr(atom, OWNER, OTHER_HIGH_WORD).is_none());
        assert!(
            registry.class_ptr(0, OWNER, MODULE).is_none(),
            "atom 0 names nothing"
        );
    }

    /// The five lookup passes: the caller's private list, its public list, both again under the
    /// user32 module, then the system list — first hit wins, and a class awaiting a 16-bit
    /// destroy is skipped in every pass.
    #[test]
    fn the_lookup_runs_five_passes() {
        let registry = registry();
        let wc = wnd_class();
        // A private class under the caller's module.
        let private_atom = register(registry, Name::Text(&wide("Mine")), &wc, compat40()).unwrap();
        // A private class under the user32 module.
        let mut wc_client = wnd_class();
        wc_client.instance = CLIENT_MODULE;
        let client_private = register(
            registry,
            Name::Text(&wide("ClientPrivate")),
            &wc_client,
            compat40(),
        )
        .unwrap();
        // A public class.
        let mut wc_public = wnd_class();
        wc_public.style = CS_GLOBALCLASS;
        let public = register(
            registry,
            Name::Text(&wide("Shared")),
            &wc_public,
            compat40(),
        )
        .unwrap();
        // A system class.
        let flags = RegisterFlags {
            server_side_proc: true,
            system_class: true,
            ..RegisterFlags::default()
        };
        let system = register(registry, Name::Text(&wide("System")), &wc, flags).unwrap();
        // A public class under the user32 module.
        let mut wc_cp = wnd_class();
        wc_cp.instance = CLIENT_MODULE;
        wc_cp.style = CS_GLOBALCLASS;
        let client_public = register(
            registry,
            Name::Text(&wide("ClientPublic")),
            &wc_cp,
            compat40(),
        )
        .unwrap();

        // Distinct names resolve through their own list's pass.
        assert!(registry.class_ptr(private_atom, OWNER, MODULE).is_some());
        assert_eq!(
            registry
                .class_ptr(client_private, OWNER, MODULE)
                .map(|id| registry.classes.at(id).module),
            Some(CLIENT_MODULE)
        );
        assert_eq!(
            registry.class_ptr(public, OWNER, MODULE).map(|id| registry
                .classes
                .at(id)
                .flags
                .system_class),
            Some(false)
        );
        assert_eq!(
            registry.class_ptr(system, OWNER, MODULE).map(|id| registry
                .classes
                .at(id)
                .flags
                .system_class),
            Some(true)
        );
        assert_eq!(
            registry
                .class_ptr(client_public, OWNER, MODULE)
                .map(|id| registry.classes.at(id).module),
            Some(CLIENT_MODULE)
        );
        // One name in several lists: the caller's private wins over the public, the public over
        // the user32-module private, that over the user32 public, that over the system.
        let name = wide("Everywhere");
        let a = register(registry, Name::Text(&name), &wc, compat40()).unwrap();
        let a_id = registry.class_ptr(a, OWNER, MODULE).unwrap();
        let mut wc_p = wnd_class();
        wc_p.style = CS_GLOBALCLASS;
        wc_p.instance = OTHER_HIGH_WORD;
        let p = register(registry, Name::Text(&name), &wc_p, compat40()).unwrap();
        let p_id = registry.list_head(List::Public(OWNER)).unwrap();
        let mut wc_c = wnd_class();
        wc_c.instance = CLIENT_MODULE;
        let c = register(registry, Name::Text(&name), &wc_c, compat40()).unwrap();
        let c_id = registry.list_head(List::Private(OWNER)).unwrap();
        let flags = RegisterFlags {
            server_side_proc: true,
            system_class: true,
            ..RegisterFlags::default()
        };
        let s = register(registry, Name::Text(&name), &wc, flags).unwrap();
        assert_eq!(a, p);
        assert_eq!(p, c);
        assert_eq!(c, s);
        let found = registry.class_ptr(a, OWNER, MODULE).unwrap();
        assert_eq!(found, a_id, "the caller's private class wins");
        // Skipping the private pass (a module with another high word): the public one wins.
        let found = registry.class_ptr(a, OWNER, OTHER_HIGH_WORD).unwrap();
        assert_eq!(found, p_id);
        // Looked up as the user32 module: its private class under that module is found.
        let found = registry.class_ptr(a, OWNER, CLIENT_MODULE).unwrap();
        assert_eq!(found, c_id);
        // A class awaiting a 16-bit destroy is skipped: the public one is found instead.
        registry.classes.at_mut(a_id).flags.wow_defer_destroy = true;
        let found = registry.class_ptr(a, OWNER, MODULE).unwrap();
        assert_eq!(found, p_id);
    }
}
