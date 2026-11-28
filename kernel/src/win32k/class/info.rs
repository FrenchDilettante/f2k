//! A class's fields as GetClassInfo and GetClassLong read them.

use rtl::user::CS_GLOBALCLASS;

use super::*;
use crate::win32k::handle::UserHandles;

impl Registry {
    /// Give the class `atom` that the process `owner` registered under `module` the narrow form
    /// `proc` of its procedure: a window a narrow caller (CreateWindowExA) creates of it takes that
    /// form and is no Unicode window, as Windows 2000's system classes' windows take their creating
    /// call's form. Only user32 asks, for the controls and dialog class it registers in every
    /// process; an unknown class is left alone.
    pub fn set_narrow_procedure(&mut self, atom: Atom, owner: Owner, module: u32, proc: u32) {
        if let Some(id) = self.inner(atom, List::Private(owner), Some(module)) {
            self.classes.at_mut(id).wnd_proc_ansi = proc;
        }
    }

    /// The fields of the class `id` that GetClassLong reads ([`rtl::window::WindowClass`]), the
    /// small icon the window manager made from the large one included (GetClassInfoEx hides it).
    pub fn class_data(&self, id: ClassId) -> rtl::window::WindowClass {
        let class = self.classes.at(id);
        rtl::window::WindowClass {
            atom: u32::from(class.atom),
            style: class.style & CS_PUBLIC,
            background: class.background,
            cb_wnd_extra: class.cb_wnd_extra.max(0) as u32,
            cb_cls_extra: class.cb_cls_extra.max(0) as u32,
            wnd_proc: class.wnd_proc,
            flags: if class.flags.ansi_proc {
                rtl::window::CLASS_ANSI_PROC
            } else {
                0
            },
            module: class.module,
            icon: self.cursors.handle_of(class.icon),
            icon_sm: self.cursors.handle_of(class.icon_sm),
            cursor: self.cursors.handle_of(class.cursor),
            menu_name: self.menu_value(id),
        }
    }

    /// The menu name of the class `id` as GetClassInfo and GetClassLong answer it: 0 for none, an
    /// integer id as it is, a string as the address its registering caller handed over.
    pub fn menu_value(&self, id: ClassId) -> u32 {
        let class = self.classes.at(id);
        match class.menu_name {
            MenuName::Text { .. } => class.menu_client,
            other => other.raw(),
        }
    }

    /// GetClassLong's and GetClassWord's read of the extra bytes of the class `id` (its base's):
    /// the `length` (2 or 4) bytes at `offset`, little-endian; InvalidIndex when they are not all
    /// inside cbClsExtra (a negative offset included).
    pub fn extra_value(&self, id: ClassId, offset: i32, length: usize) -> Result<u32, Failure> {
        let base = self.classes.at(id).base;
        let extra = self.classes.at(base).cb_cls_extra.max(0) as usize;
        let offset = usize::try_from(offset).map_err(|_| Failure::InvalidIndex)?;
        if offset + length > extra {
            return Err(Failure::InvalidIndex);
        }
        let bytes = &self.classes.at(base).extra[offset..offset + length];
        Ok(bytes
            .iter()
            .rev()
            .fold(0, |value, &byte| value << 8 | byte as u32))
    }

    /// Make the small icon of the class `atom` the process `owner` registered under `module` from
    /// its large one, when it has an icon and no small icon, as Windows 2000's registration does:
    /// GetClassLong(GCL_HICONSM) answers it, GetClassInfoEx hides it.
    pub fn cache_small_icon(
        &mut self,
        handles: &mut UserHandles,
        atom: Atom,
        owner: Owner,
        module: u32,
    ) {
        let Some(id) = self
            .inner(atom, List::Private(owner), Some(module))
            .or_else(|| self.inner(atom, List::Public(owner), Some(module)))
        else {
            return;
        };
        let class = self.classes.at(id);
        if class.icon.is_some() && class.icon_sm.is_none() {
            self.create_class_sm_icon(handles, id);
        }
    }

    /// GetClassInfo: the class `name` resolves to for the process `owner` looking it up as
    /// `module` (the user32 module when none given). The style is masked to the public bits (and
    /// CS_GLOBALCLASS is masked out of a server-registered class for a 4.0-compatible caller);
    /// the instance maps as the platform's rules say; a system-created small icon is hidden as
    /// null.
    pub fn get_class_info(
        &self,
        name: Name,
        module: Option<u32>,
        owner: Owner,
        compat40: bool,
    ) -> Result<ClassInfo, Failure> {
        let module = module.unwrap_or(CLIENT_MODULE);
        let atom = name.atom(&self.atoms);
        let Some(id) = self.class_ptr(atom, owner, module) else {
            return Err(Failure::ClassDoesNotExist);
        };
        let class = self.classes.at(id);
        let mut style = class.style & CS_PUBLIC;
        if class.flags.server_class && compat40 {
            style &= !CS_GLOBALCLASS;
        }
        let instance = if compat40 {
            if module == CLIENT_MODULE {
                0
            } else {
                module
            }
        } else if class.module == WINDOW_MANAGER_MODULE || class.module == CLIENT_MODULE {
            CLIENT_MODULE
        } else {
            class.module
        };
        let icon_sm = match class.icon_sm {
            Some(cursor) if self.cursors.secret(cursor) => 0,
            other => self.cursors.handle_of(other),
        };
        Ok(ClassInfo {
            atom: class.atom,
            style,
            cb_cls_extra: class.cb_cls_extra,
            cb_wnd_extra: class.cb_wnd_extra,
            instance,
            icon: self.cursors.handle_of(class.icon),
            cursor: self.cursors.handle_of(class.cursor),
            icon_sm,
            background: class.background,
            menu_name: class.menu_name,
            menu_value: self.menu_value(id),
            wnd_proc: class.wnd_proc,
            ansi_proc: class.flags.ansi_proc,
            wnd_proc_ansi: class.wnd_proc_ansi,
        })
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;
    use rtl::user::CS_HREDRAW;
    use rtl::window::GCLP_HICON;

    use super::*;
    use crate::status::NtStatus;
    use crate::win32k::class::testkit::*;

    /// GetClassInfo: an unknown class fails with ERROR_CLASS_DOES_NOT_EXIST (1411); a found
    /// class answers its atom, the style masked to the public bits (CS_GLOBALCLASS masked out of
    /// a server-registered class for a 4.0-compatible caller), the mapped instance, the
    /// handles, the background, and the menu name; a system-created small icon is hidden as
    /// null.
    #[test]
    fn get_class_info_maps_the_fields() {
        let registry = registry();
        let (_cursor, cursor_handle) = make_cursor(registry);
        let (_icon, icon_handle) = make_cursor(registry);
        let mut wc = wnd_class();
        wc.style = CS_HREDRAW | 0x8000_0000; // an internal bit, masked out of the answer
        wc.cursor = cursor_handle;
        wc.icon = icon_handle;
        let name = wide("Foo");
        let atom = register(registry, Name::Text(&name), &wc, compat40()).unwrap();
        let err = registry
            .get_class_info(Name::Text(&wide("Nope")), None, OWNER, true)
            .unwrap_err();
        assert_eq!(err, Failure::ClassDoesNotExist);
        assert_eq!(err.code(), 1411);
        let info = registry
            .get_class_info(Name::Text(&name), Some(MODULE), OWNER, true)
            .unwrap();
        assert_eq!(info.atom, atom);
        assert_eq!(info.style, CS_HREDRAW, "only the public bits");
        assert_eq!(info.cursor, cursor_handle);
        assert_eq!(info.icon, icon_handle);
        assert_eq!(info.background, 6);
        assert_eq!(info.instance, MODULE);
        assert_eq!(info.menu_name, MenuName::None);
        // A class registered under the user32 module, looked up with a null module: the
        // instance answers null for a 4.0 caller.
        let mut wc_client = wnd_class();
        wc_client.instance = CLIENT_MODULE;
        let client_name = wide("ClientFoo");
        register(registry, Name::Text(&client_name), &wc_client, compat40()).unwrap();
        let info = registry
            .get_class_info(Name::Text(&client_name), None, OWNER, true)
            .unwrap();
        assert_eq!(
            info.instance, 0,
            "the user32 module's classes answer a null instance"
        );
        // Pre-4.0: a class of the window manager's module answers the user32 module.
        let mut wc_sys = wnd_class();
        wc_sys.instance = WINDOW_MANAGER_MODULE;
        wc_sys.style = CS_GLOBALCLASS;
        let flags = RegisterFlags::default(); // pre-4.0
        register(registry, Name::Text(&wide("Sys")), &wc_sys, flags).unwrap();
        let info = registry
            .get_class_info(Name::Text(&wide("Sys")), None, OWNER, false)
            .unwrap();
        assert_eq!(info.instance, CLIENT_MODULE);
        // A server-registered CS_GLOBALCLASS class: the bit is masked out for a 4.0 caller.
        let mut wc_srv = wnd_class();
        wc_srv.style = CS_GLOBALCLASS | CS_HREDRAW;
        let flags = RegisterFlags {
            server_side_proc: true,
            server_class: true,
            win40_compat: true,
            ..RegisterFlags::default()
        };
        let atom = register(registry, Name::Text(&wide("Srv")), &wc_srv, flags).unwrap();
        let info = registry
            .get_class_info(Name::Text(&wide("Srv")), Some(MODULE), OWNER, true)
            .unwrap();
        assert_eq!(info.style & CS_GLOBALCLASS, 0);
        let info = registry
            .get_class_info(Name::Text(&wide("Srv")), Some(MODULE), OWNER, false)
            .unwrap();
        assert_eq!(
            info.style & CS_GLOBALCLASS,
            CS_GLOBALCLASS,
            "pre-4.0 keeps it"
        );
        // A synthesized small icon is hidden as null.
        let class = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let mut wnd = window(class);
        assert!(registry.reference_class(class, &mut wnd));
        let srv = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let wnd = window(srv);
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
        let info = registry
            .get_class_info(Name::Text(&wide("Srv")), Some(MODULE), OWNER, true)
            .unwrap();
        assert_eq!(info.icon_sm, 0, "the synthesized small icon is secret");
    }

    /// What GetClassLong reads, as the guiclass capture shows Windows 2000's: the small icon the
    /// registration made from the large one (which GetClassInfo hides), the menu name as the
    /// address its caller handed over, the extra bytes by offset, a dword past them refused.
    #[test]
    fn the_class_data_get_class_long_reads() {
        let registry = registry();
        let (icon_id, icon) = registry.make_cursor_record(true, false).unwrap();
        let mut wc = wnd_class();
        wc.icon = icon;
        wc.cb_cls_extra = 8;
        wc.menu_name = 0x0012_3450;
        let atom = registry
            .register_class(
                &wc,
                Name::Text(&wide("Data")),
                MenuArg::Text(&wide("F2KMenu")),
                OWNER,
                compat40(),
                DESKTOP,
            )
            .unwrap();
        let Fixture { registry, handles } = registry;
        registry.cache_small_icon(handles, atom, OWNER, MODULE);
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let data = registry.class_data(id);
        assert_eq!(data.icon, icon);
        assert_ne!(data.icon_sm, 0);
        assert_ne!(data.icon_sm, icon);
        assert_eq!(
            (data.cb_cls_extra, data.menu_name, data.module),
            (8, 0x0012_3450, MODULE)
        );
        assert_eq!(registry.classes.at(id).icon, Some(icon_id));
        let info = registry
            .get_class_info(Name::Atom(atom), Some(MODULE), OWNER, true)
            .unwrap();
        assert_eq!((info.icon_sm, info.menu_value), (0, 0x0012_3450));
        registry.write_extra_dword(id, 0, 0x1122_3344);
        registry.write_extra_dword(id, 4, 0x5566_7788);
        assert_eq!(registry.extra_value(id, 2, 4), Ok(0x7788_1122));
        assert_eq!(registry.extra_value(id, 6, 2), Ok(0x5566));
        assert_eq!(registry.extra_value(id, 5, 4), Err(Failure::InvalidIndex));
        assert_eq!(registry.extra_value(id, -4, 4), Err(Failure::InvalidIndex));
        assert_eq!(Failure::InvalidIndex.status(), NtStatus(0xC007_0585));
    }
}
