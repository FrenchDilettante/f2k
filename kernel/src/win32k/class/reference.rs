//! A class's window count: a window referencing and dereferencing its class, through a clone on
//! another desktop.

use super::*;
use crate::win32k::handle::UserHandles;

impl Registry {
    /// A window of the class `class` is created: same desktop, just the count up; another
    /// desktop, a clone of the class is made (or reused) for it and both counts go up, with the
    /// window pointing at the clone.
    pub fn reference_class(&mut self, class: ClassId, window: &mut Window) -> bool {
        if self.classes.at(class).desktop == window.desktop {
            self.classes.at_mut(class).window_count += 1;
            return true;
        }
        // Find a clone on the window's desktop.
        let mut clone = self.classes.at(class).clones;
        let mut found = None;
        while let Some(c) = clone {
            if self.classes.at(c).desktop == window.desktop {
                found = Some(c);
                break;
            }
            clone = self.classes.at(c).next;
        }
        let clone = match found {
            Some(c) => c,
            None => match self.make_clone(class, window.desktop) {
                Some(c) => c,
                None => return false,
            },
        };
        self.classes.at_mut(class).window_count += 1;
        self.classes.at_mut(clone).window_count += 1;
        window.class = clone;
        true
    }

    /// Make a clone of the base class `class` for the desktop `desktop`: a copy of the record with
    /// its own cursor locks and a zero count, linked into the base's clone list.
    fn make_clone(&mut self, class: ClassId, desktop: u32) -> Option<ClassId> {
        let id = self.classes.allocate()?;
        let mut record = *self.classes.at(class);
        record.desktop = desktop;
        record.base = class;
        record.clones = None;
        record.next = self.classes.at(class).clones;
        record.window_count = 0;
        record.class_dc = None;
        // The cursors are locked into the clone afresh.
        record.icon = record.icon.inspect(|&c| self.cursors.lock(c));
        record.icon_sm = record.icon_sm.inspect(|&c| self.cursors.lock(c));
        record.cursor = record.cursor.inspect(|&c| self.cursors.lock(c));
        *self.classes.at_mut(id) = record;
        self.classes.at_mut(class).clones = Some(id);
        Some(id)
    }

    /// A window of the class is destroyed: the count down, and a clone whose count reaches zero
    /// is destroyed with it (the base's count goes down too).
    pub fn dereference_class(&mut self, handles: &mut UserHandles, window: &mut Window) {
        let class = window.class;
        debug_assert!(self.classes.at(class).window_count >= 1);
        self.classes.at_mut(class).window_count -= 1;
        if class != self.classes.at(class).base {
            let base = self.classes.at(class).base;
            debug_assert!(self.classes.at(base).window_count >= 1);
            self.classes.at_mut(base).window_count -= 1;
            if self.classes.at(class).window_count == 0 {
                self.destroy_clone(handles, class, base);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::win32k::class::testkit::*;

    /// Reference and dereference: on the class's own desktop just the count goes up and down; on
    /// another desktop a clone is made (or reused), both counts go up, the window points at the
    /// clone, and the clone is destroyed when its count reaches zero.
    #[test]
    fn reference_and_dereference_class() {
        let registry = registry();
        let (cursor, handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.cursor = handle;
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        // Same desktop: the count up and down.
        let mut wnd = window(id);
        assert!(registry.reference_class(id, &mut wnd));
        assert_eq!(registry.classes.at(id).window_count, 1);
        assert_eq!(wnd.class, id);
        registry.dereference_class(&mut wnd);
        assert_eq!(registry.classes.at(id).window_count, 0);
        // Another desktop: a clone is made, both counts up, the window points at the clone.
        let mut other = Window {
            class: id,
            owner: OWNER,
            desktop: DESKTOP + 1,
        };
        assert!(registry.reference_class(id, &mut other));
        let clone = other.class;
        assert_ne!(clone, id);
        assert_eq!(registry.classes.at(clone).desktop, DESKTOP + 1);
        assert_eq!(registry.classes.at(clone).base, id);
        assert_eq!(registry.classes.at(id).window_count, 1);
        assert_eq!(registry.classes.at(clone).window_count, 1);
        assert_eq!(
            registry.classes.at(clone).cursor,
            Some(cursor),
            "the clone holds its own lock"
        );
        assert_eq!(registry.cursors.locks(cursor), 2);
        // The same desktop again reuses the clone.
        let mut again = Window {
            class: id,
            owner: OWNER,
            desktop: DESKTOP + 1,
        };
        assert!(registry.reference_class(id, &mut again));
        assert_eq!(again.class, clone);
        assert_eq!(registry.classes.at(clone).window_count, 2);
        // Dereference down to zero destroys the clone.
        registry.dereference_class(&mut again);
        assert!(registry.classes.is_live(clone));
        registry.dereference_class(&mut other);
        assert!(
            !registry.classes.is_live(clone),
            "the clone at zero was destroyed"
        );
        assert_eq!(registry.classes.at(id).window_count, 0);
        assert_eq!(
            registry.cursors.locks(cursor),
            1,
            "the clone's lock went with it"
        );
    }
}
