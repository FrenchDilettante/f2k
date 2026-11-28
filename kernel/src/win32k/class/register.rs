//! Registration: a class's record made, filled, its handles locked and linked into its list.

use rtl::user::CS_GLOBALCLASS;
use rtl::window::{
    REGISTER_ANSI_PROC,
    REGISTER_SERVER_CLASS,
    REGISTER_SERVER_SIDE_PROC,
    REGISTER_SYSTEM_CLASS,
    REGISTER_WIN40_COMPAT,
};

use super::*;
use crate::win32k::handle::UserHandles;

/// The flags a registration carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RegisterFlags {
    pub win40_compat: bool,
    pub server_side_proc: bool,
    pub system_class: bool,
    pub server_class: bool,
    /// The procedure takes the narrow forms of the messages ([`REGISTER_ANSI_PROC`]).
    pub ansi_proc: bool,
}

impl RegisterFlags {
    /// The service's flags word.
    pub fn from_bits(bits: u32) -> Self {
        RegisterFlags {
            win40_compat: bits & REGISTER_WIN40_COMPAT != 0,
            server_side_proc: bits & REGISTER_SERVER_SIDE_PROC != 0,
            system_class: bits & REGISTER_SYSTEM_CLASS != 0,
            server_class: bits & REGISTER_SERVER_CLASS != 0,
            ansi_proc: bits & REGISTER_ANSI_PROC != 0,
        }
    }

    /// A user-mode registration's flags word: the caller may ask for the 4.0 compatibility and a
    /// server class, never for a system class or a server-side procedure — only the window
    /// manager registers those, on its own boot path
    /// ([`crate::win32k::window::WindowManager::boot_desktop`]). ERROR_INVALID_PARAMETER for
    /// either.
    pub fn from_user_bits(bits: u32) -> Result<Self, Failure> {
        if bits & (REGISTER_SYSTEM_CLASS | REGISTER_SERVER_SIDE_PROC) != 0 {
            return Err(Failure::InvalidParameter);
        }
        Ok(Self::from_bits(bits))
    }
}

impl Registry {
    /// Register the class `wc` describes, named `class_name` with the menu name `menu`, for the
    /// process `owner` on the desktop `desktop`: the record made and filled, its handles validated
    /// and locked, and linked at the head of its list. The class-name atom is the answer.
    #[allow(clippy::too_many_arguments)]
    pub fn register_class(
        &mut self,
        handles: &UserHandles,
        wc: &WndClassExW,
        class_name: Name,
        menu: MenuArg,
        owner: Owner,
        flags: RegisterFlags,
        desktop: u32,
    ) -> Result<Atom, Failure> {
        // Not under the window manager's own module, but for a system registration or a
        // pre-4.0-compatible caller.
        if !flags.system_class
            && !flags.server_side_proc
            && wc.instance == WINDOW_MANAGER_MODULE
            && flags.win40_compat
        {
            return Err(Failure::InvalidParameter);
        }

        // A "#ddddd" string names its integer atom, as the atom functions read it: the class is
        // registered under that atom, with no table entry; an invalid one ("#0", "#49152") fails.
        let class_name = match class_name {
            Name::Text(units) => match crate::atom::integer_atom(units) {
                Some(Ok(atom)) => Name::Atom(atom),
                Some(Err(_)) => return Err(Failure::InvalidParameter),
                None => class_name,
            },
            Name::Atom(_) => class_name,
        };

        // The duplicate checks run before any allocation: a private class of the same name and
        // module, and a public class of the same name when CS_GLOBALCLASS is asked. A
        // server-side registration skips both.
        let lookup = class_name.atom(&self.atoms);
        if lookup != 0 && !flags.server_side_proc {
            if self
                .inner(lookup, List::Private(owner), Some(wc.instance))
                .is_some()
            {
                return Err(Failure::ClassAlreadyExists);
            }
            if wc.style & CS_GLOBALCLASS != 0
                && self.inner(lookup, List::Public(owner), None).is_some()
            {
                return Err(Failure::ClassAlreadyExists);
            }
        }

        // The record, zeroed: the class-extra area is never copied from the caller.
        if wc.cb_cls_extra < 0 || wc.cb_cls_extra as usize > MAX_CLASS_EXTRA {
            return Err(Failure::OutOfMemory);
        }
        // The owner's record, which holds its lists: made at its first class.
        self.processes
            .make(owner, crate::win32k::pages())
            .map_err(|_| Failure::OutOfMemory)?;
        let id = self.classes.allocate().ok_or(Failure::OutOfMemory)?;
        {
            let class = self.classes.at_mut(id);
            class.style = wc.style;
            class.wnd_proc = wc.wnd_proc;
            class.cb_cls_extra = wc.cb_cls_extra;
            class.cb_wnd_extra = wc.cb_wnd_extra;
            class.module = wc.instance;
            class.background = wc.background;
            class.desktop = desktop;
            class.base = id;
            class.flags = Flags {
                server_side_proc: flags.server_side_proc,
                system_class: flags.system_class,
                server_class: flags.server_class,
                ansi_proc: flags.ansi_proc,
                ..Flags::default()
            };
        }

        // The icon and cursor handles, validated and locked in this order: cursor, icon, small
        // icon. A handle naming no cursor fails a 4.0-compatible caller; an older one has the
        // field silently set to none. A null handle is always fine.
        for (which, raw) in [
            (Which::Cursor, wc.cursor),
            (Which::Icon, wc.icon),
            (Which::IconSm, wc.icon_sm),
        ] {
            if let Err(failure) =
                self.validate_and_lock_cursor(handles, id, which, raw, flags.win40_compat)
            {
                self.release_unlinked(id);
                return Err(failure);
            }
        }

        // The class-name atom: a string goes through the table (unpinned, so it can be deleted
        // at teardown); an integer atom is the name itself, no table entry.
        let (atom, added) = match class_name {
            Name::Text(units) => (self.atoms.add(units, false), true),
            Name::Atom(atom) => (atom, false),
        };
        if atom == 0 {
            // The table is full: no atom to delete, just the cursor locks and the record.
            self.release_unlinked(id);
            return Err(Failure::OutOfMemory);
        }
        {
            let class = self.classes.at_mut(id);
            class.atom = atom;
            class.atom_added = added;
        }

        // The ANSI copy of the class name: the string converted, or '#' plus the atom's decimal
        // digits for an integer atom.
        match class_name {
            Name::Text(units) => {
                if units.len() >= MAX_ANSI_NAME {
                    self.release_unlinked(id);
                    return Err(Failure::OutOfMemory);
                }
                let class = self.classes.at_mut(id);
                for (at, &unit) in units.iter().enumerate() {
                    class.ansi_name[at] = rtl::cp1252::wc_to_mb(unit);
                }
                class.ansi_name[units.len()] = 0;
                class.ansi_len = units.len() as u16;
            }
            Name::Atom(atom) => {
                let class = self.classes.at_mut(id);
                let mut at = 0;
                class.ansi_name[at] = b'#';
                at += 1;
                let mut digits = [0u8; 5];
                let mut value = atom as u32;
                let mut count = 0;
                loop {
                    digits[count] = b'0' + (value % 10) as u8;
                    value /= 10;
                    count += 1;
                    if value == 0 {
                        break;
                    }
                }
                for &digit in digits[..count].iter().rev() {
                    class.ansi_name[at] = digit;
                    at += 1;
                }
                class.ansi_name[at] = 0;
                class.ansi_len = at as u16;
            }
        }

        // The menu name: copied into the record's own buffer when a non-empty string, none when
        // an empty string or null, the raw id when an integer id.
        let menu_name = match menu {
            MenuArg::None => MenuName::None,
            MenuArg::Id(id) => MenuName::Id(id),
            MenuArg::Text(units) => {
                if units.is_empty() {
                    MenuName::None
                } else if units.len() > MAX_MENU_NAME {
                    self.release_unlinked(id);
                    return Err(Failure::OutOfMemory);
                } else {
                    let mut stored = [0u16; MAX_MENU_NAME];
                    stored[..units.len()].copy_from_slice(units);
                    MenuName::Text {
                        len: units.len() as u16,
                        units: stored,
                    }
                }
            }
        };
        let client = if matches!(menu_name, MenuName::Text { .. }) {
            wc.menu_name
        } else {
            0
        };
        self.classes.at_mut(id).menu_name = menu_name;
        self.classes.at_mut(id).menu_client = client;

        // Link at the head of the right list: the system list for a system class, the process's
        // public list for a server-side or CS_GLOBALCLASS class, its private list otherwise.
        let list = if flags.server_side_proc || wc.style & CS_GLOBALCLASS != 0 {
            if flags.system_class {
                List::System
            } else {
                List::Public(owner)
            }
        } else {
            List::Private(owner)
        };
        let next = self.list_head(list);
        self.classes.at_mut(id).next = next;
        self.set_list_head(list, Some(id));

        Ok(atom)
    }

    /// Validate the handle `raw` and lock it into the class `id`'s slot `which`.
    fn validate_and_lock_cursor(
        &mut self,
        handles: &UserHandles,
        id: ClassId,
        which: Which,
        raw: u32,
        compat40: bool,
    ) -> Result<(), Failure> {
        if raw == 0 {
            self.set_cursor_slot(id, which, None);
            return Ok(());
        }
        match self.cursors.validate(handles, raw) {
            Some(cursor) => {
                self.cursors.lock(cursor);
                self.set_cursor_slot(id, which, Some(cursor));
            }
            None => {
                if compat40 {
                    return Err(Failure::InvalidParameter);
                }
                // A pre-4.0 caller: the field is silently set to none.
                self.set_cursor_slot(id, which, None);
            }
        }
        Ok(())
    }

    fn cursor_slot(pool: &mut ClassPool, id: ClassId, which: Which) -> &mut Option<CursorId> {
        let class = pool.at_mut(id);
        match which {
            Which::Cursor => &mut class.cursor,
            Which::Icon => &mut class.icon,
            Which::IconSm => &mut class.icon_sm,
        }
    }

    fn set_cursor_slot(&mut self, id: ClassId, which: Which, value: Option<CursorId>) {
        *Self::cursor_slot(&mut self.classes, id, which) = value;
    }

    /// Release a record that was never linked, on a registration failure: the class-name atom if
    /// it was added, then the cursor locks in the reverse of the order they were taken, then the
    /// record. The string copies are the record's own buffers, so they need no freeing.
    fn release_unlinked(&mut self, id: ClassId) {
        let (atom, added) = {
            let class = self.classes.at(id);
            (class.atom, class.atom_added)
        };
        if added && atom != 0 {
            self.atoms.delete(atom);
        }
        for which in [Which::IconSm, Which::Icon, Which::Cursor] {
            let slot = Self::cursor_slot(&mut self.classes, id, which);
            self.cursors.unlock_slot(slot);
        }
        self.classes.free(id);
    }
}

/// Which cursor slot of a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    Cursor,
    Icon,
    IconSm,
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;
    use rtl::user::{CS_BYTEALIGNCLIENT, CS_BYTEALIGNWINDOW, CS_HREDRAW, CS_OWNDC};

    use super::*;
    use crate::status::NtStatus;
    use crate::win32k::class::testkit::*;

    /// A user-mode registration may ask for the 4.0 compatibility and a server class; a system
    /// class or a server-side procedure is refused with ERROR_INVALID_PARAMETER (87).
    #[test]
    fn user_mode_registers_no_system_class() {
        assert_eq!(
            RegisterFlags::from_user_bits(REGISTER_WIN40_COMPAT | REGISTER_SERVER_CLASS),
            Ok(RegisterFlags {
                win40_compat: true,
                server_class: true,
                ..RegisterFlags::default()
            })
        );
        assert_eq!(
            RegisterFlags::from_user_bits(0),
            Ok(RegisterFlags::default())
        );
        for bits in [
            REGISTER_SYSTEM_CLASS,
            REGISTER_SERVER_SIDE_PROC,
            REGISTER_WIN40_COMPAT | REGISTER_SYSTEM_CLASS | REGISTER_SERVER_SIDE_PROC,
        ] {
            let refused = RegisterFlags::from_user_bits(bits).unwrap_err();
            assert_eq!(refused, Failure::InvalidParameter);
            assert_eq!(refused.code(), 87);
            assert_eq!(refused.status(), NtStatus::from_win32(87));
        }
    }

    /// A 4.0-compatible application may not register a class under the window manager's own
    /// module handle (ERROR_INVALID_PARAMETER, 87); a pre-4.0 caller and a system registration
    /// may.
    #[test]
    fn the_window_managers_own_module_is_rejected_for_4_0_apps() {
        let registry = registry();
        let mut wc = wnd_class();
        wc.instance = WINDOW_MANAGER_MODULE;
        let name = Name::Text(&wide("Foo"));
        let err = register(registry, name, &wc, compat40()).unwrap_err();
        assert_eq!(err, Failure::InvalidParameter);
        assert_eq!(err.code(), 87);
        // Pre-4.0: accepted.
        let flags = RegisterFlags::default();
        assert!(register(registry, name, &wc, flags).is_ok());
        // Server-side registration: accepted even 4.0-compatible.
        let flags = RegisterFlags {
            win40_compat: true,
            server_side_proc: true,
            ..RegisterFlags::default()
        };
        assert!(register(registry, name, &wc, flags).is_ok());
    }

    /// The byte-align styles are accepted and stored (they are no longer honored, but no error).
    #[test]
    fn the_byte_align_styles_are_stored() {
        let registry = registry();
        let mut wc = wnd_class();
        wc.style = CS_BYTEALIGNCLIENT | CS_BYTEALIGNWINDOW;
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert_eq!(
            registry.classes.at(id).style,
            CS_BYTEALIGNCLIENT | CS_BYTEALIGNWINDOW
        );
    }

    /// An icon/cursor handle that names no cursor: for a 4.0-compatible caller the registration
    /// fails with ERROR_INVALID_PARAMETER (87) and leaves nothing behind; for an older caller
    /// the field is silently set to none and registration continues. A null handle is always
    /// fine.
    #[test]
    fn invalid_cursor_handles_fail_only_for_4_0_compat() {
        let registry = registry();
        let (cursor, handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.cursor = 0xDEAD; // names no cursor
        let name = Name::Text(&wide("Foo"));
        let err = register(registry, name, &wc, compat40()).unwrap_err();
        assert_eq!(err, Failure::InvalidParameter);
        assert_eq!(err.code(), 87);
        assert_eq!(
            registry.class_ptr(registry.atoms.find(&wide("Foo")), OWNER, MODULE),
            None
        );
        // Pre-4.0: the field is NULLed, registration continues.
        let atom = register(registry, name, &wc, RegisterFlags::default()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert_eq!(registry.classes.at(id).cursor, None);
        // A valid handle is locked into the record.
        wc.cursor = handle;
        let atom = register(registry, Name::Text(&wide("Bar")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert_eq!(registry.classes.at(id).cursor, Some(cursor));
        assert_eq!(registry.cursors.locks(cursor), 1);
        // Null is fine.
        wc.cursor = 0;
        assert!(register(registry, Name::Text(&wide("Baz")), &wc, compat40()).is_ok());
    }

    /// The background brush is not validated at registration: any value is stored as-is.
    #[test]
    fn the_background_is_stored_unvalidated() {
        let registry = registry();
        let mut wc = wnd_class();
        wc.background = 0xBEEF;
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert_eq!(registry.classes.at(id).background, 0xBEEF);
    }

    /// A late failure after the record was made cleans up in order: the atom is deleted, the
    /// cursor locks go back down, the record's slot is freed — and an atom-table failure deletes
    /// no atom (there is none) but still releases everything else.
    #[test]
    fn a_late_failure_cleans_up() {
        let registry = registry();
        let (cursor, handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.cursor = handle;
        let name_units = wide("Foo");
        // A menu name that does not fit fails after the atom was added and the cursor locked.
        let long_menu = vec![b'm' as u16; MAX_MENU_NAME + 1];
        let err = registry
            .register_class(
                &wc,
                Name::Text(&name_units),
                MenuArg::Text(&long_menu),
                OWNER,
                compat40(),
                DESKTOP,
            )
            .unwrap_err();
        assert_eq!(err, Failure::OutOfMemory);
        assert_eq!(registry.atoms.find(&name_units), 0, "the atom was deleted");
        assert_eq!(
            registry.cursors.locks(cursor),
            0,
            "the cursor lock was released"
        );
        assert_eq!(
            registry.list_head(List::Private(OWNER)),
            None,
            "nothing was linked"
        );
        // The slot was freed: registering again succeeds, and unregistering it releases the
        // cursor lock again.
        let atom = register(registry, Name::Text(&name_units), &wc, compat40()).unwrap();
        assert!(atom >= 0xC000);
        registry
            .unregister_class(Name::Text(&name_units), OWNER, MODULE)
            .unwrap();
        assert_eq!(registry.cursors.locks(cursor), 0);
        // Atom-table exhaustion: no atom to delete, the rest still released.
        registry.atoms.next = 0;
        let other = wide("Bar");
        let err = register(registry, Name::Text(&other), &wc, compat40()).unwrap_err();
        assert_eq!(err, Failure::OutOfMemory);
        assert_eq!(registry.atoms.find(&other), 0);
        assert_eq!(registry.cursors.locks(cursor), 0);
        // A pool that cannot grow (no page left): no record, no atom, no link.
        registry.atoms.next = 0xD000; // the table's numbering back in range
        let before = registry.classes.live() as usize;
        crate::win32k::test_pages::budget(0);
        let mut made = 0;
        let err = loop {
            let name = Name::Text(&wide(&format!("Class{made}")));
            match register(registry, name, &wc, compat40()) {
                Ok(_) => made += 1,
                Err(err) => break err,
            }
        };
        crate::win32k::test_pages::unlimited();
        assert_eq!(err, Failure::OutOfMemory);
        assert_eq!(
            made,
            CLASSES_PER_CHUNK - before,
            "the chunk's free slots, no more"
        );
        let last = wide(&format!("Class{made}"));
        assert_eq!(registry.atoms.find(&last), 0, "no atom was added");
        // The live classes hold the cursor's locks; the failed one added none.
        assert_eq!(registry.cursors.locks(cursor), made as u32);
        // With pages again, the pool grows and the same registration succeeds.
        register(registry, Name::Text(&last), &wc, compat40()).unwrap();
        assert_eq!(registry.cursors.locks(cursor), made as u32 + 1);
    }

    /// A string class name goes through the atom table: the duplicate check uses the lookup
    /// atom, the record's atom is the added one, and it is unpinned so teardown can delete it.
    #[test]
    fn string_names_go_through_the_atom_table() {
        let registry = registry();
        let name_units = wide("Foo");
        let wc = wnd_class();
        let atom = register(registry, Name::Text(&name_units), &wc, compat40()).unwrap();
        assert!((0xC000..=0xFFFF).contains(&atom));
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let class = registry.classes.at(id);
        assert_eq!(class.atom, atom);
        assert!(class.atom_added);
        assert!(!registry.atoms.is_pinned(atom));
        // Re-registering the same name from the same module: ERROR_CLASS_ALREADY_EXISTS (1410).
        let err = register(registry, Name::Text(&name_units), &wc, compat40()).unwrap_err();
        assert_eq!(err, Failure::ClassAlreadyExists);
        assert_eq!(err.code(), 1410);
    }

    /// An integer-atom class name bypasses the table: the atom is stored as given, no table
    /// entry is made, the duplicate check still applies, and the atom is the answer even though
    /// it is below the string atoms' range.
    #[test]
    fn integer_atom_names_bypass_the_table() {
        let registry = registry();
        let wc = wnd_class();
        let atom = register(registry, Name::Atom(0x8002), &wc, compat40()).unwrap();
        assert_eq!(atom, 0x8002);
        assert!(!registry.atoms.contains(0x8002));
        let id = registry.class_ptr(0x8002, OWNER, MODULE).unwrap();
        assert_eq!(registry.classes.at(id).atom, 0x8002);
        assert!(!registry.classes.at(id).atom_added);
        let err = register(registry, Name::Atom(0x8002), &wc, compat40()).unwrap_err();
        assert_eq!(err, Failure::ClassAlreadyExists);
    }

    /// A "#ddddd" class name is the atom functions' integer atom, the same in a registration and
    /// a lookup: "#123" registers atom 123 with no table entry and "#00123" finds it; "#0" and
    /// "#49152" fail the registration and name no class; "#12a" is a string name.
    #[test]
    fn integer_names_register_and_find_their_atom() {
        let registry = registry();
        let wc = wnd_class();
        let atom = register(registry, Name::Text(&wide("#123")), &wc, compat40()).unwrap();
        assert_eq!(atom, 123);
        assert!(!registry.atoms.contains(123));
        assert_eq!(registry.atom_of(Name::Text(&wide("#00123"))), 123);
        let err = register(registry, Name::Atom(123), &wc, compat40()).unwrap_err();
        assert_eq!(err, Failure::ClassAlreadyExists);
        for name in ["#0", "#49152"] {
            let err = register(registry, Name::Text(&wide(name)), &wc, compat40()).unwrap_err();
            assert_eq!(err, Failure::InvalidParameter, "{name}");
            assert_eq!(registry.atom_of(Name::Text(&wide(name))), 0, "{name}");
        }
        let atom = register(registry, Name::Text(&wide("#12a")), &wc, compat40()).unwrap();
        assert!(atom >= FIRST_STRING_ATOM, "a string atom");
    }

    /// The ANSI class-name copy: the string converted, or '#' plus the atom's decimal digits for
    /// an integer atom.
    #[test]
    fn the_ansi_name_is_a_copy() {
        let registry = registry();
        let wc = wnd_class();
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let class = registry.classes.at(id);
        assert_eq!(&class.ansi_name[..4], b"Foo\0");
        assert_eq!(class.ansi_len, 3);
        let atom = register(registry, Name::Atom(0x8002), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let class = registry.classes.at(id);
        assert_eq!(&class.ansi_name[..7], b"#32770\0");
        assert_eq!(class.ansi_len, 6);
    }

    /// A private class may shadow a public or system class of the same name (the public-list
    /// duplicate check runs only when CS_GLOBALCLASS is asked); a duplicate CS_GLOBALCLASS
    /// fails with 1410; the same name under a different module's high word is no duplicate.
    #[test]
    fn the_duplicate_rules() {
        let registry = registry();
        let mut wc = wnd_class();
        wc.style = CS_GLOBALCLASS;
        let bar = wide("Bar");
        // A public class, then the same name as CS_GLOBALCLASS again: 1410.
        let atom = register(registry, Name::Text(&bar), &wc, compat40()).unwrap();
        assert_eq!(
            registry.list_head(List::Public(OWNER)),
            Some(registry.class_ptr(atom, OWNER, MODULE).unwrap())
        );
        let err = register(registry, Name::Text(&bar), &wc, compat40()).unwrap_err();
        assert_eq!(err, Failure::ClassAlreadyExists);
        // The same name privately (no CS_GLOBALCLASS): allowed, and it shadows the public one.
        wc.style = CS_HREDRAW;
        let private = register(registry, Name::Text(&bar), &wc, compat40()).unwrap();
        assert_eq!(private, atom);
        let found = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert_ne!(found, registry.list_head(List::Public(OWNER)).unwrap());
        assert_eq!(registry.list_head(List::Private(OWNER)), Some(found));
        // The same name under another module's high word: two private classes coexist, the
        // newer at the head of the private list.
        wc.instance = OTHER_HIGH_WORD;
        let other = register(registry, Name::Text(&bar), &wc, compat40()).unwrap();
        assert_eq!(other, atom);
        let head = registry.list_head(List::Private(OWNER)).unwrap();
        assert_eq!(registry.class_ptr(atom, OWNER, OTHER_HIGH_WORD), Some(head));
        assert_eq!(registry.class_ptr(atom, OWNER, MODULE), Some(found));
        // The other process cannot see the private class.
        assert_eq!(registry.class_ptr(atom, OTHER_OWNER, MODULE), None);
    }

    /// A server-side registration skips the duplicate checks entirely and links into the public
    /// list (or the system list when it is a system class).
    #[test]
    fn server_side_registration_skips_the_duplicate_check() {
        let registry = registry();
        let wc = wnd_class();
        let name = Name::Text(&wide("Sys"));
        let flags = RegisterFlags {
            server_side_proc: true,
            ..RegisterFlags::default()
        };
        let first = register(registry, name, &wc, flags).unwrap();
        let second = register(registry, name, &wc, flags).unwrap();
        assert_eq!(first, second);
        // Both are in the public list, the newer at the head.
        let head = registry.list_head(List::Public(OWNER)).unwrap();
        let next = registry.classes.at(head).next.unwrap();
        assert_eq!(registry.class_ptr(first, OWNER, MODULE), Some(head));
        assert_eq!(registry.classes.at(next).atom, first);
        // A system class links into the system list.
        let flags = RegisterFlags {
            server_side_proc: true,
            system_class: true,
            ..RegisterFlags::default()
        };
        let atom = register(registry, Name::Text(&wide("Sys2")), &wc, flags).unwrap();
        assert_eq!(
            registry.list_head(List::System),
            Some(registry.class_ptr(atom, OWNER, MODULE).unwrap())
        );
    }

    /// The fields a registration copies into the record: the WNDCLASSEXW's tail by value, the
    /// window count zero, the class-extra area zeroed (never copied), the strings copied into
    /// the record's own buffers.
    #[test]
    fn registration_copies_the_fields() {
        let registry = registry();
        let (cursor, handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.style = CS_HREDRAW | CS_OWNDC;
        wc.wnd_proc = 0x0040_2000;
        wc.cb_cls_extra = 8;
        wc.cb_wnd_extra = 4;
        wc.instance = MODULE;
        wc.cursor = handle;
        wc.background = 6;
        let menu = wide("File");
        let atom = registry
            .register_class(
                &wc,
                Name::Text(&wide("Foo")),
                MenuArg::Text(&menu),
                OWNER,
                compat40(),
                DESKTOP,
            )
            .unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let class = registry.classes.at(id);
        assert_eq!(class.style, wc.style);
        assert_eq!(class.wnd_proc, wc.wnd_proc);
        assert_eq!(class.cb_cls_extra, 8);
        assert_eq!(class.cb_wnd_extra, 4);
        assert_eq!(class.module, MODULE);
        assert_eq!(class.cursor, Some(cursor));
        assert_eq!(class.background, 6);
        assert_eq!(class.window_count, 0);
        assert_eq!(class.base, id);
        assert!(
            class.extra[..8].iter().all(|&b| b == 0),
            "the extra area is zeroed"
        );
        assert_eq!(
            class.menu_name,
            MenuName::Text {
                len: 4,
                units: {
                    let mut u = [0u16; MAX_MENU_NAME];
                    u[..4].copy_from_slice(&menu);
                    u
                }
            }
        );
        // An empty menu-name string becomes none; an integer id is kept as a value.
        let atom = registry
            .register_class(
                &wc,
                Name::Text(&wide("Empty")),
                MenuArg::Text(&[]),
                OWNER,
                compat40(),
                DESKTOP,
            )
            .unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert_eq!(registry.classes.at(id).menu_name, MenuName::None);
        let atom = registry
            .register_class(
                &wc,
                Name::Text(&wide("Id")),
                MenuArg::Id(7),
                OWNER,
                compat40(),
                DESKTOP,
            )
            .unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert_eq!(registry.classes.at(id).menu_name, MenuName::Id(7));
    }
}
