//! The class registry's host tests' kit: a registry of each test's own, and the helpers the
//! tests register classes and make windows with.

use rtl::user::{CS_HREDRAW, CS_VREDRAW};

use super::*;
use crate::win32k::handle::UserHandles;

/// A registry and the user handle table its cursors' handles are in (the window registry's on
/// target): the registry's calls that take the table, lent it.
pub(super) struct Fixture {
    pub(super) registry: &'static mut Registry,
    pub(super) handles: Box<UserHandles>,
}

impl core::ops::Deref for Fixture {
    type Target = Registry;

    fn deref(&self) -> &Registry {
        self.registry
    }
}

impl core::ops::DerefMut for Fixture {
    fn deref_mut(&mut self) -> &mut Registry {
        self.registry
    }
}

impl Fixture {
    pub(super) fn register_class(
        &mut self,
        wc: &WndClassExW,
        class_name: Name,
        menu: MenuArg,
        owner: Owner,
        flags: RegisterFlags,
        desktop: u32,
    ) -> Result<Atom, Failure> {
        self.registry
            .register_class(&self.handles, wc, class_name, menu, owner, flags, desktop)
    }

    pub(super) fn unregister_class(
        &mut self,
        name: Name,
        owner: Owner,
        module: u32,
    ) -> Result<(), Failure> {
        self.registry
            .unregister_class(&mut self.handles, name, owner, module)
    }

    pub(super) fn destroy_owner_classes(&mut self, owner: Owner) {
        self.registry
            .destroy_owner_classes(&mut self.handles, owner);
    }

    pub(super) fn dereference_class(&mut self, window: &mut Window) {
        self.registry.dereference_class(&mut self.handles, window);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn set_class_long(
        &mut self,
        window: &Window,
        caller: Owner,
        index: i32,
        value: u32,
        menu: MenuArg,
        view: Option<&WindowView>,
        windows: &mut dyn Iterator<Item = WindowView>,
        notify: &mut dyn FnMut(&WindowView, WindowNotice),
    ) -> Result<u32, Failure> {
        self.registry.set_class_long(
            &mut self.handles,
            window,
            caller,
            index,
            value,
            menu,
            view,
            windows,
            notify,
        )
    }

    /// A cursor or icon record with its handle, as the GDI side would make one.
    pub(super) fn make_cursor_record(
        &mut self,
        is_icon: bool,
        secret: bool,
    ) -> Option<(CursorId, u32)> {
        self.registry
            .cursors
            .make(&mut self.handles, is_icon, secret)
    }

    pub(super) fn validate_cursor(&self, handle: u32) -> Option<CursorId> {
        self.registry.cursors.validate(&self.handles, handle)
    }
}

/// A fresh registry, leaked at its final address (the pool's records stay put, as on target),
/// and a fresh handle table.
pub(super) fn registry() -> &'static mut Fixture {
    let mut registry = Box::<Registry>::new_uninit();
    let mut handles = Box::<UserHandles>::new_uninit();
    // SAFETY: the boxes are valid, aligned and the records' final address once leaked.
    unsafe {
        Registry::write_empty(registry.as_mut_ptr());
        UserHandles::write_empty(handles.as_mut_ptr());
    }
    // SAFETY: written whole just above.
    Box::leak(Box::new(Fixture {
        registry: Box::leak(unsafe { registry.assume_init() }),
        handles: unsafe { handles.assume_init() },
    }))
}

/// The test's process and module handles: module handles match by high word.
pub(super) const OWNER: Owner = 1;
pub(super) const OTHER_OWNER: Owner = 2;
pub(super) const MODULE: u32 = 0x0040_0000;
pub(super) const SAME_HIGH_WORD: u32 = 0x0040_9ABC;
pub(super) const OTHER_HIGH_WORD: u32 = 0x0050_0000;
/// The one desktop.
pub(super) const DESKTOP: u32 = 1;

/// A WNDCLASSEXW as an application fills it.
pub(super) fn wnd_class() -> WndClassExW {
    WndClassExW {
        cb_size: 48,
        style: CS_HREDRAW | CS_VREDRAW,
        wnd_proc: 0x0040_1000,
        cb_cls_extra: 0,
        cb_wnd_extra: 0,
        instance: MODULE,
        icon: 0,
        cursor: 0,
        background: 6, // COLOR_WINDOW + 1, a system color
        menu_name: 0,
        class_name: 0,
        icon_sm: 0,
    }
}

/// The 4.0-compatible registration flags.
pub(super) fn compat40() -> RegisterFlags {
    RegisterFlags {
        win40_compat: true,
        ..RegisterFlags::default()
    }
}

/// Register `name` for the test's process and module.
pub(super) fn register(
    registry: &mut Fixture,
    name: Name,
    wc: &WndClassExW,
    flags: RegisterFlags,
) -> Result<Atom, Failure> {
    registry.register_class(wc, name, MenuArg::None, OWNER, flags, DESKTOP)
}

/// A cursor record with its handle, as the GDI side would make one.
pub(super) fn make_cursor(registry: &mut Fixture) -> (CursorId, u32) {
    registry.make_cursor_record(false, false).unwrap()
}

/// A notification sink that ignores everything.
pub(super) fn noop(_: &WindowView, _: WindowNotice) {}

/// No window for the icon-change notification to visit.
pub(super) fn no_views() -> core::iter::Empty<WindowView> {
    core::iter::empty()
}

/// A window of `class` on the test's desktop, owned by the test's process.
pub(super) fn window(class: ClassId) -> Window {
    Window {
        class,
        owner: OWNER,
        desktop: DESKTOP,
    }
}
