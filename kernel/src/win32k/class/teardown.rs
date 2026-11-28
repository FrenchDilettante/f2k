//! Unregistering and teardown: a class, its clones and a process's classes destroyed, and the
//! class's small icon made and destroyed.

use super::*;
use crate::win32k::handle::UserHandles;

impl Registry {
    /// Unregister the class `name` for the process `owner` registered under `module`: the
    /// private list is tried first, then the public list. Refused while the class has windows.
    pub fn unregister_class(
        &mut self,
        handles: &mut UserHandles,
        name: Name,
        owner: Owner,
        module: u32,
    ) -> Result<(), Failure> {
        let atom = name.atom(&self.atoms);
        let found = self
            .inner(atom, List::Private(owner), Some(module))
            .map(|id| (id, List::Private(owner)))
            .or_else(|| {
                self.inner(atom, List::Public(owner), None)
                    .map(|id| (id, List::Public(owner)))
            });
        let Some((id, list)) = found else {
            return Err(Failure::ClassDoesNotExist);
        };
        if self.classes.at(id).window_count != 0 {
            return Err(Failure::ClassHasWindows);
        }
        self.destroy_class(handles, id, list, owner);
        Ok(())
    }

    /// A process's end: its classes go, the private list first, then the public one. Its windows
    /// went first ([`crate::win32k::window::WindowManager::end_process`]), so none of its classes
    /// has one.
    pub fn destroy_owner_classes(&mut self, handles: &mut UserHandles, owner: Owner) {
        for list in [List::Private(owner), List::Public(owner)] {
            while let Some(id) = self.list_head(list) {
                self.destroy_class(handles, id, list, owner);
            }
        }
    }

    pub fn class_atom(&self, id: ClassId) -> Atom {
        self.classes.at(id).atom
    }

    /// How many classes the processes' lists hold (the system list aside): with no process left,
    /// each is one a process's end missed.
    pub fn process_classes(&self) -> usize {
        let mut count = 0;
        for owner in self.processes.owners() {
            if owner == SYSTEM_OWNER {
                continue;
            }
            for list in [List::Private(owner), List::Public(owner)] {
                let mut cursor = self.list_head(list);
                while let Some(id) = cursor {
                    count += 1;
                    cursor = self.classes.at(id).next;
                }
            }
        }
        count
    }

    /// Destroy the class `id` linked in `list`: the teardown in order — the clones, the atom, the
    /// class DC and the brush (a base class), then the small icon, the icon/cursor unlocks, the
    /// unlink and the record.
    fn destroy_class(&mut self, handles: &mut UserHandles, id: ClassId, list: List, owner: Owner) {
        debug_assert_eq!(self.classes.at(id).window_count, 0, "a class with windows");
        if self.classes.at(id).base == id {
            while let Some(clone) = self.classes.at(id).clones {
                self.destroy_clone(handles, clone, id);
            }
            let (atom, added) = {
                let class = self.classes.at(id);
                (class.atom, class.atom_added)
            };
            if added {
                // A pinned atom survives the delete (and answers 0).
                self.atoms.delete(atom);
            }
            if let Some(dc) = self.classes.at(id).class_dc {
                destroy_class_dc(dc);
            }
            if self.destroy_class_brush(id, owner) {
                delete_gdi_brush(self.classes.at(id).background);
            }
        }
        self.destroy_class_sm_icon(handles, id);
        // The icon, small icon and cursor unlocks, in that order.
        let icon = self.classes.at(id).icon;
        let icon_sm = self.classes.at(id).icon_sm;
        let cursor = self.classes.at(id).cursor;
        if icon.is_some() {
            self.cursors.unlock_slot(&mut self.classes.at_mut(id).icon);
        }
        if icon_sm.is_some() {
            self.cursors
                .unlock_slot(&mut self.classes.at_mut(id).icon_sm);
        }
        if cursor.is_some() {
            self.cursors
                .unlock_slot(&mut self.classes.at_mut(id).cursor);
        }
        self.unlink(list, id);
        self.classes.free(id);
    }

    /// Destroy a clone of the base class `base`: the shared teardown without the base-only parts
    /// (the atom, the menu name, the class DC, the brush), unlinked from the base's clone list.
    pub(super) fn destroy_clone(
        &mut self,
        handles: &mut UserHandles,
        clone: ClassId,
        base: ClassId,
    ) {
        self.destroy_class_sm_icon(handles, clone);
        let icon = self.classes.at(clone).icon;
        let icon_sm = self.classes.at(clone).icon_sm;
        let cursor = self.classes.at(clone).cursor;
        if icon.is_some() {
            self.cursors
                .unlock_slot(&mut self.classes.at_mut(clone).icon);
        }
        if icon_sm.is_some() {
            self.cursors
                .unlock_slot(&mut self.classes.at_mut(clone).icon_sm);
        }
        if cursor.is_some() {
            self.cursors
                .unlock_slot(&mut self.classes.at_mut(clone).cursor);
        }
        // Unlink from the base's clone list.
        let mut previous = None;
        let mut cursor_id = self.classes.at(base).clones;
        while let Some(current) = cursor_id {
            if current == clone {
                let next = self.classes.at(current).next;
                match previous {
                    None => self.classes.at_mut(base).clones = next,
                    Some(previous) => self.classes.at_mut(previous).next = next,
                };
                break;
            }
            previous = Some(current);
            cursor_id = self.classes.at(current).next;
        }
        self.classes.free(clone);
    }

    /// The class brush's fate: a system color is never a GDI object, and a brush shared with
    /// another class in any of the three lists is left alone (the walks run over the public,
    /// then the private, then the system list). Whether the GDI object itself is deleted.
    fn destroy_class_brush(&mut self, id: ClassId, owner: Owner) -> bool {
        let background = self.classes.at(id).background;
        if background <= MAX_SYSTEM_COLOR_HANDLE {
            return false;
        }
        for list in [List::Public(owner), List::Private(owner), List::System] {
            let mut cursor = self.list_head(list);
            while let Some(other) = cursor {
                let class = self.classes.at(other);
                if other != id && class.background == background {
                    return false;
                }
                cursor = class.next;
            }
        }
        true
    }

    /// Destroy the cached small icon, when the class has one: the cursor destroyed and unlocked,
    /// the flag cleared. Whether there was one.
    pub(super) fn destroy_class_sm_icon(&mut self, handles: &mut UserHandles, id: ClassId) -> bool {
        if !self.classes.at(id).flags.cached_sm_icon {
            return false;
        }
        if let Some(cursor) = self.classes.at(id).icon_sm {
            self.cursors.destroy(handles, cursor);
            self.cursors
                .unlock_slot(&mut self.classes.at_mut(id).icon_sm);
        }
        self.classes.at_mut(id).flags.cached_sm_icon = false;
        true
    }

    /// Synthesize the small icon from the icon, when the class has an icon but no small icon:
    /// the copy is locked in, and the cached flag is set only when the lock landed.
    pub(super) fn create_class_sm_icon(&mut self, handles: &mut UserHandles, id: ClassId) {
        let Some(icon) = self.classes.at(id).icon else {
            return;
        };
        let is_icon = self.cursors.is_icon(icon);
        let copy = self.cursors.copy_image(handles, icon, is_icon);
        self.cursors
            .lock_slot(&mut self.classes.at_mut(id).icon_sm, copy);
        if self.classes.at(id).icon_sm.is_some() {
            self.classes.at_mut(id).flags.cached_sm_icon = true;
        }
    }
}

/// Destroy a class's DC (the GDI slice's seam: no class DCs exist yet).
fn destroy_class_dc(_dc: u32) {}

/// Delete a GDI brush object (the GDI slice's seam: no GDI brush objects exist yet).
fn delete_gdi_brush(_brush: u32) {}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;
    use rtl::user::CS_GLOBALCLASS;
    use rtl::window::GCLP_HICON;

    use super::*;
    use crate::win32k::class::testkit::*;

    /// Unregister: the happy path removes the class and deletes its atom, releases the cursor
    /// locks and frees the record; a class with windows is refused with
    /// ERROR_CLASS_HAS_WINDOWS (1412); an unknown name or wrong owner with
    /// ERROR_CLASS_DOES_NOT_EXIST (1411); an integer-atom name unregisters too.
    #[test]
    fn unregister_class_rules() {
        let registry = registry();
        let (cursor, handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.cursor = handle;
        let name = wide("Foo");
        let atom = register(registry, Name::Text(&name), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        // With a window: 1412, the class stays.
        let mut wnd = window(id);
        assert!(registry.reference_class(id, &mut wnd));
        let err = registry
            .unregister_class(Name::Text(&name), OWNER, MODULE)
            .unwrap_err();
        assert_eq!(err, Failure::ClassHasWindows);
        assert_eq!(err.code(), 1412);
        assert!(registry.classes.is_live(id));
        registry.dereference_class(&mut wnd);
        // Happy path.
        registry
            .unregister_class(Name::Text(&name), OWNER, MODULE)
            .unwrap();
        assert_eq!(registry.atoms.find(&name), 0, "the atom was deleted");
        assert!(!registry.classes.is_live(id), "the record was freed");
        assert_eq!(registry.cursors.locks(cursor), 0, "the cursor was unlocked");
        assert_eq!(registry.list_head(List::Private(OWNER)), None);
        // Unknown name, or the right name under the wrong module: 1411.
        let err = registry
            .unregister_class(Name::Text(&name), OWNER, MODULE)
            .unwrap_err();
        assert_eq!(err, Failure::ClassDoesNotExist);
        assert_eq!(err.code(), 1411);
        register(registry, Name::Text(&name), &wc, compat40()).unwrap();
        let err = registry
            .unregister_class(Name::Text(&name), OWNER, OTHER_HIGH_WORD)
            .unwrap_err();
        assert_eq!(err, Failure::ClassDoesNotExist);
        // An integer-atom name unregisters too, and its record is freed.
        register(registry, Name::Atom(0x8002), &wc, compat40()).unwrap();
        let id = registry.class_ptr(0x8002, OWNER, MODULE).unwrap();
        registry
            .unregister_class(Name::Atom(0x8002), OWNER, MODULE)
            .unwrap();
        assert!(!registry.classes.is_live(id));
    }

    /// Teardown: the class's atom is deleted (a pinned one survives), the clones go first, the
    /// cached small icon is destroyed, the cursor locks are released, the record is unlinked and
    /// freed.
    #[test]
    fn the_teardown_order() {
        let registry = registry();
        let (cursor, handle) = make_cursor(registry);
        let (icon, icon_handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.cursor = handle;
        wc.icon = icon_handle;
        wc.background = 0x1000; // a real brush handle, above the system colors
        let name = wide("Foo");
        let atom = register(registry, Name::Text(&name), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        // A clone, a window, a cached small icon.
        let mut other = Window {
            class: id,
            owner: OWNER,
            desktop: DESKTOP + 1,
        };
        assert!(registry.reference_class(id, &mut other));
        let clone = other.class;
        let mut wnd = window(id);
        assert!(registry.reference_class(id, &mut wnd));
        // Change the icon to another one: a small icon is synthesized from it and cached.
        let (_, other_handle) = make_cursor(registry);
        registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_HICON,
                other_handle,
                MenuArg::None,
                None,
                &mut no_views(),
                &mut |_, _| {},
            )
            .unwrap();
        let sm = registry.classes.at(id).icon_sm.unwrap();
        assert!(registry.classes.at(id).flags.cached_sm_icon);
        registry.dereference_class(&mut wnd);
        registry.dereference_class(&mut other);
        // Unregister: the whole teardown.
        registry
            .unregister_class(Name::Text(&name), OWNER, MODULE)
            .unwrap();
        assert_eq!(registry.atoms.find(&name), 0, "the atom was deleted");
        assert!(!registry.classes.is_live(id));
        assert!(!registry.classes.is_live(clone), "the clone went first");
        assert_eq!(registry.cursors.locks(cursor), 0);
        assert_eq!(
            registry.validate_cursor(registry.cursors.handle_of(Some(icon))),
            Some(icon),
            "the icon itself survives"
        );
        assert_eq!(
            registry.validate_cursor(registry.cursors.handle_of(Some(sm))),
            None,
            "the cached small icon was destroyed"
        );
        assert_eq!(registry.list_head(List::Private(OWNER)), None);
        // A pinned class-name atom survives the teardown's delete.
        let atom = register(registry, Name::Text(&wide("Pinned")), &wc, compat40()).unwrap();
        registry.atoms.set_pinned_range(atom, atom);
        registry
            .unregister_class(Name::Text(&wide("Pinned")), OWNER, MODULE)
            .unwrap();
        assert!(
            registry.atoms.contains(atom),
            "the pinned atom was not deleted"
        );
    }

    /// The class brush's deletion rules: a system color (a handle up to 28) is never a GDI
    /// object; a brush shared with another class in any of the three lists is left alone; a
    /// brush no other class references is deleted.
    #[test]
    fn the_brush_deletion_rules() {
        let registry = registry();
        let mut system = wnd_class();
        system.background = 6;
        let atom = register(registry, Name::Text(&wide("SysColor")), &system, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert!(
            !registry.destroy_class_brush(id, OWNER),
            "COLOR_WINDOW+1 is a system color"
        );
        let mut edge = wnd_class();
        edge.background = 28;
        let atom = register(registry, Name::Text(&wide("Edge")), &edge, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert!(
            !registry.destroy_class_brush(id, OWNER),
            "28 is still a system color handle"
        );
        // A real brush, alone: deleted.
        let mut real = wnd_class();
        real.background = 0x1000;
        let atom = register(registry, Name::Text(&wide("Real")), &real, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        assert!(registry.destroy_class_brush(id, OWNER));
        // Shared with a private class of the same process: not deleted.
        let mut share = wnd_class();
        share.background = 0x1000;
        let atom2 = register(registry, Name::Text(&wide("Share")), &share, compat40()).unwrap();
        let id2 = registry.class_ptr(atom2, OWNER, MODULE).unwrap();
        assert!(
            !registry.destroy_class_brush(id, OWNER),
            "shared with a private class"
        );
        // Shared only via the system list: still not deleted.
        let flags = RegisterFlags {
            server_side_proc: true,
            system_class: true,
            ..RegisterFlags::default()
        };
        let mut sys = wnd_class();
        sys.background = 0x1000;
        register(registry, Name::Text(&wide("SysShare")), &sys, flags).unwrap();
        assert!(
            !registry.destroy_class_brush(id2, OWNER),
            "shared with a system class"
        );
        // A different brush is unaffected.
        let mut other_brush = wnd_class();
        other_brush.background = 0x2000;
        let atom4 = register(
            registry,
            Name::Text(&wide("Other")),
            &other_brush,
            compat40(),
        )
        .unwrap();
        let id4 = registry.class_ptr(atom4, OWNER, MODULE).unwrap();
        assert!(
            registry.destroy_class_brush(id4, OWNER),
            "no other class references it"
        );
    }

    /// A process's end destroys its classes: the private list first, then the public one, and
    /// another process's classes are untouched.
    #[test]
    fn the_process_end_destroys_its_classes() {
        let registry = registry();
        let wc = wnd_class();
        register(registry, Name::Text(&wide("A")), &wc, compat40()).unwrap();
        let mut wc_p = wnd_class();
        wc_p.style = CS_GLOBALCLASS;
        register(registry, Name::Text(&wide("B")), &wc_p, compat40()).unwrap();
        let mut wc_other = wnd_class();
        wc_other.instance = OTHER_HIGH_WORD;
        let c = registry
            .register_class(
                &wc_other,
                Name::Text(&wide("C")),
                MenuArg::None,
                OTHER_OWNER,
                compat40(),
                DESKTOP,
            )
            .unwrap();
        registry.destroy_owner_classes(OWNER);
        assert_eq!(registry.list_head(List::Private(OWNER)), None);
        assert_eq!(registry.list_head(List::Public(OWNER)), None);
        assert_eq!(registry.atoms.find(&wide("A")), 0);
        assert_eq!(registry.atoms.find(&wide("B")), 0);
        assert!(registry
            .classes
            .is_live(registry.class_ptr(c, OTHER_OWNER, OTHER_HIGH_WORD).unwrap()));
    }
}
