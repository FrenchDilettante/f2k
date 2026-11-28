//! The cursor and icon class changes, and the icon-change notice to the class's windows.

use rtl::window::{GCLP_HCURSOR, GCLP_HICON, GCLP_HICONSM};

use super::*;
use crate::win32k::handle::UserHandles;

/// The notice for `window` when `class`'s icon changed, none for another class's window: destroy
/// the small icon when it asked for drag-icon queries, redraw the title when it has no small-icon
/// property of its own.
fn notice_for(window: &WindowView, class: ClassId) -> Option<WindowNotice> {
    (window.class == class).then_some(WindowNotice {
        destroy_sm_icon: window.query_drag_icon,
        redraw_title: !window.has_own_icon_sm,
    })
}

impl Registry {
    /// The cursor/icon class change: the handle validated (an invalid one records its failure and
    /// the field is set to none), then the icon-change decision on the base class and the same
    /// change on every clone. The old handle, revalidated, is the answer.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn set_class_cursor(
        &mut self,
        handles: &mut UserHandles,
        class: ClassId,
        index: i32,
        data: u32,
        view: Option<&WindowView>,
        windows: &mut dyn Iterator<Item = WindowView>,
        notify: &mut dyn FnMut(&WindowView, WindowNotice),
    ) -> CursorSet {
        let mut failure = None;
        let mut new = None;
        if data != 0 {
            match self.cursors.validate(handles, data) {
                Some(cursor) => new = Some(cursor),
                None => {
                    failure = Some(if index == GCLP_HICON || index == GCLP_HICONSM {
                        Failure::InvalidIconHandle
                    } else {
                        Failure::InvalidCursorHandle
                    });
                }
            }
        }
        let base = self.classes.at(class).base;
        let old = match index {
            GCLP_HICON | GCLP_HICONSM => self.set_class_icon(
                handles,
                base,
                new,
                index == GCLP_HICONSM,
                view,
                windows,
                notify,
            ),
            GCLP_HCURSOR => self
                .cursors
                .lock_slot(&mut self.classes.at_mut(base).cursor, new),
            _ => None,
        };
        // The same for each clone.
        let mut clone = self.classes.at(base).clones;
        while let Some(c) = clone {
            match index {
                GCLP_HICON | GCLP_HICONSM => {
                    self.set_class_icon(
                        handles,
                        c,
                        new,
                        index == GCLP_HICONSM,
                        view,
                        windows,
                        notify,
                    );
                }
                GCLP_HCURSOR => {
                    self.cursors
                        .lock_slot(&mut self.classes.at_mut(c).cursor, new);
                }
                _ => {}
            }
            clone = self.classes.at(c).next;
        }
        CursorSet {
            old: self.cursors.handle_of(old),
            failure,
        }
    }

    /// The icon-change decision for one class: the cached small icon destroyed first when the big
    /// icon changes, the new icon locked in, a small icon synthesized when there is an icon but no
    /// small one, and the class's windows notified (all of them when the class has more than one,
    /// just the calling one otherwise). The old cursor, revalidated, is returned.
    #[allow(clippy::too_many_arguments)]
    fn set_class_icon(
        &mut self,
        handles: &mut UserHandles,
        class: ClassId,
        new: Option<CursorId>,
        small: bool,
        view: Option<&WindowView>,
        windows: &mut dyn Iterator<Item = WindowView>,
        notify: &mut dyn FnMut(&WindowView, WindowNotice),
    ) -> Option<CursorId> {
        let old = if small {
            self.classes.at(class).icon_sm
        } else {
            self.classes.at(class).icon
        };
        if old == new {
            return old;
        }
        let mut redraw = true;
        let mut old_handle = self.cursors.handle_of(old);
        if !small {
            // Setting the icon destroys the cached small icon first; if that fails, no redraw.
            if self.classes.at(class).icon_sm.is_some()
                && !self.destroy_class_sm_icon(handles, class)
            {
                redraw = false;
            }
            self.cursors
                .lock_slot(&mut self.classes.at_mut(class).icon, new);
        } else {
            // A system-created small icon is never answered to the caller.
            if self.classes.at(class).flags.cached_sm_icon {
                self.destroy_class_sm_icon(handles, class);
                old_handle = 0;
            }
            self.cursors
                .lock_slot(&mut self.classes.at_mut(class).icon_sm, new);
        }
        if self.classes.at(class).icon.is_some() && self.classes.at(class).icon_sm.is_none() {
            self.create_class_sm_icon(handles, class);
        }
        if redraw {
            if self.classes.at(class).window_count > 1 {
                for window in windows {
                    if let Some(notice) = notice_for(&window, class) {
                        notify(&window, notice);
                    }
                }
            } else if let Some(window) = view {
                if let Some(notice) = notice_for(window, class) {
                    notify(window, notice);
                }
            }
        }
        if old_handle == 0 {
            None
        } else {
            self.cursors.revalidate(handles, old_handle)
        }
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::win32k::class::testkit::*;

    /// The icon change notifies exactly the class's windows: with more than one window of the
    /// class, every window of the class on the desktop is visited (and only those); with one,
    /// just the calling window. Each is told to destroy its small icon when it asked for
    /// drag-icon queries and to redraw its title when it has no small-icon property of its own.
    /// The cached small icon is destroyed first, a small icon is synthesized from the icon, and
    /// the old handle is revalidated before it is answered.
    #[test]
    fn the_icon_change_notifies_the_class_windows() {
        let registry = registry();
        let (_old_icon, old_handle) = make_cursor(registry);
        let (new_icon, new_handle) = make_cursor(registry);
        registry.make_cursor_record(true, false); // a spare record so the synthesis has room
        let mut wc = wnd_class();
        wc.icon = old_handle;
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        // Two windows of the class.
        let mut w1 = window(id);
        let mut w2 = window(id);
        assert!(registry.reference_class(id, &mut w1));
        assert!(registry.reference_class(id, &mut w2));
        assert_eq!(registry.classes.at(id).window_count, 2);
        let wnd = window(id);
        // The windows on the desktop: two of the class (one asking for drag icons, one with its
        // own small icon), one of another class.
        let other_atom = register(
            registry,
            Name::Text(&wide("Other")),
            &wnd_class(),
            compat40(),
        )
        .unwrap();
        let other = registry.class_ptr(other_atom, OWNER, MODULE).unwrap();
        let views = [
            WindowView {
                class: id,
                query_drag_icon: true,
                has_own_icon_sm: false,
            },
            WindowView {
                class: id,
                query_drag_icon: false,
                has_own_icon_sm: true,
            },
            WindowView {
                class: other,
                query_drag_icon: true,
                has_own_icon_sm: false,
            },
        ];
        let mut notices: Vec<(ClassId, WindowNotice)> = Vec::new();
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_HICON,
                new_handle,
                MenuArg::None,
                None,
                &mut views.iter().copied(),
                &mut |w, n| notices.push((w.class, n)),
            )
            .unwrap();
        assert_eq!(old, old_handle, "the old handle, revalidated");
        assert_eq!(registry.classes.at(id).icon, Some(new_icon));
        // The small icon was synthesized from the icon and marked cached.
        let sm = registry
            .classes
            .at(id)
            .icon_sm
            .expect("a synthesized small icon");
        assert!(registry.classes.at(id).flags.cached_sm_icon);
        assert!(registry.cursors.secret(sm));
        assert_eq!(registry.cursors.locks(sm), 1);
        // Only the class's two windows were notified, each with its own notice.
        assert_eq!(notices.len(), 2);
        assert!(notices.iter().all(|(c, _)| *c == id));
        assert_eq!(
            notices[0].1,
            WindowNotice {
                destroy_sm_icon: true,
                redraw_title: true
            }
        );
        assert_eq!(
            notices[1].1,
            WindowNotice {
                destroy_sm_icon: false,
                redraw_title: false
            }
        );
        // With a single window of the class, only the calling window is notified.
        let mut single = Window {
            class: id,
            owner: OWNER,
            desktop: DESKTOP + 5,
        };
        assert!(registry.reference_class(id, &mut single));
        // (window_count is now 3; drop the two earlier ones)
        registry.dereference_class(&mut w1);
        registry.dereference_class(&mut w2);
        assert_eq!(registry.classes.at(id).window_count, 1);
        let view = WindowView {
            class: id,
            query_drag_icon: false,
            has_own_icon_sm: false,
        };
        let mut got: Vec<WindowNotice> = Vec::new();
        let (_, third_handle) = make_cursor(registry);
        registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_HICON,
                third_handle,
                MenuArg::None,
                Some(&view),
                &mut views.iter().copied(),
                &mut |_, n| got.push(n),
            )
            .unwrap();
        assert_eq!(got.len(), 1, "just the calling window");
        assert_eq!(
            got[0],
            WindowNotice {
                destroy_sm_icon: false,
                redraw_title: true
            }
        );
        // Setting the same icon is a no-op: no notification, no synthesis, the old icon back.
        let mut got: Vec<WindowNotice> = Vec::new();
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_HICON,
                third_handle,
                MenuArg::None,
                Some(&view),
                &mut views.iter().copied(),
                &mut |_, n| got.push(n),
            )
            .unwrap();
        assert_eq!(old, third_handle);
        assert!(got.is_empty(), "the same icon changes nothing");
    }

    /// The small-icon change with a system-created cached icon: the cached one is destroyed and
    /// the old value is answered as null (apps never see it); the new icon is locked in.
    #[test]
    fn the_small_icon_change_hides_the_cached_one() {
        let registry = registry();
        let (_icon, icon_handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.icon = icon_handle;
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let mut wnd = window(id);
        assert!(registry.reference_class(id, &mut wnd));
        let wnd = window(id);
        // Set another icon: a small icon is synthesized from it and cached.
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
        let cached = registry.classes.at(id).icon_sm.unwrap();
        let cached_handle = registry.cursors.handle_of(Some(cached));
        assert!(registry.classes.at(id).flags.cached_sm_icon);
        // Change the small icon: the cached one is destroyed, the answer is null.
        let (sm, sm_handle) = make_cursor(registry);
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_HICONSM,
                sm_handle,
                MenuArg::None,
                None,
                &mut no_views(),
                &mut |_, _| {},
            )
            .unwrap();
        assert_eq!(old, 0, "the system-created small icon is never answered");
        assert!(!registry.classes.at(id).flags.cached_sm_icon);
        assert_eq!(
            registry.validate_cursor(cached_handle),
            None,
            "the cached icon was destroyed"
        );
        assert_eq!(registry.classes.at(id).icon_sm, Some(sm));
        assert_eq!(registry.cursors.locks(sm), 1);
    }

    /// A cursor change through GCLP_HCURSOR locks the new cursor and answers the old handle; an
    /// invalid handle fails with ERROR_INVALID_CURSOR_HANDLE (1402) / the icon indexes with
    /// ERROR_INVALID_ICON_HANDLE (1414), and the field is set to none either way.
    #[test]
    fn the_cursor_change_validates_the_handle() {
        let registry = registry();
        let (old_cursor, old_handle) = make_cursor(registry);
        let (new_cursor, new_handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.cursor = old_handle;
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let wnd = window(id);
        let noop = &mut noop as &mut dyn FnMut(&WindowView, WindowNotice);
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_HCURSOR,
                new_handle,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, old_handle);
        assert_eq!(registry.classes.at(id).cursor, Some(new_cursor));
        assert_eq!(registry.cursors.locks(old_cursor), 0);
        assert_eq!(registry.cursors.locks(new_cursor), 1);
        // An invalid cursor handle: 1402, the field set to none.
        let err = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_HCURSOR,
                0xDEAD,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap_err();
        assert_eq!(err, Failure::InvalidCursorHandle);
        assert_eq!(err.code(), 1402);
        assert_eq!(registry.classes.at(id).cursor, None);
        // An invalid icon handle: 1414.
        let err = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_HICON,
                0xDEAD,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap_err();
        assert_eq!(err, Failure::InvalidIconHandle);
        assert_eq!(err.code(), 1414);
    }
}
