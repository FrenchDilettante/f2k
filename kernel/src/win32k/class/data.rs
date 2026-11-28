//! The class-data changes: SetClassWord, SetClassLong and the negative-index hub, over the
//! class-extra area and the field table.

use rtl::window::{
    GCLP_HCURSOR,
    GCLP_HICON,
    GCLP_HICONSM,
    GCLP_MENUNAME,
    GCLP_WNDPROC,
    GCL_CBCLSEXTRA,
};

use super::*;
use crate::win32k::handle::UserHandles;

/// The width of a class field a negative index names, on the 32-bit platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Width {
    Word,
    DWord,
    Pointer,
}

impl Width {
    const fn size(self) -> usize {
        match self {
            Width::Word => 2,
            Width::DWord | Width::Pointer => 4,
        }
    }
}

/// The class field a GCL_*/GCLP_* index names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClassField {
    IconSm,
    Atom,
    Style,
    WndProc,
    CbClsExtra,
    CbWndExtra,
    Module,
    Icon,
    Cursor,
    Background,
    MenuName,
}

/// One index's field and width.
#[derive(Clone, Copy)]
struct FieldEntry {
    field: ClassField,
    width: Width,
}

/// The negative-index table: entry i is the index (i + GCLP_HICONSM) = (i - 34). The indexes the
/// class-change hub intercepts (the wndproc, the icon/cursor, the menu name, cbClsExtra) keep
/// their entries, as the table they stand in for does.
const FIELDS: [Option<FieldEntry>; 27] = [
    Some(FieldEntry {
        field: ClassField::IconSm,
        width: Width::Pointer,
    }), // -34 GCLP_HICONSM
    None, // -33
    Some(FieldEntry {
        field: ClassField::Atom,
        width: Width::Word,
    }), // -32 GCW_ATOM
    None, // -31
    None, // -30
    None, // -29
    None, // -28
    None, // -27
    Some(FieldEntry {
        field: ClassField::Style,
        width: Width::DWord,
    }), // -26 GCL_STYLE
    None, // -25
    Some(FieldEntry {
        field: ClassField::WndProc,
        width: Width::Pointer,
    }), // -24 GCL_WNDPROC
    None, // -23
    None, // -22
    None, // -21
    Some(FieldEntry {
        field: ClassField::CbClsExtra,
        width: Width::DWord,
    }), // -20 GCL_CBCLSEXTRA
    None, // -19
    Some(FieldEntry {
        field: ClassField::CbWndExtra,
        width: Width::DWord,
    }), // -18 GCL_CBWNDEXTRA
    None, // -17
    Some(FieldEntry {
        field: ClassField::Module,
        width: Width::DWord,
    }), // -16 GCL_HMODULE
    None, // -15
    Some(FieldEntry {
        field: ClassField::Icon,
        width: Width::Pointer,
    }), // -14 GCL_HICON
    None, // -13
    Some(FieldEntry {
        field: ClassField::Cursor,
        width: Width::Pointer,
    }), // -12 GCL_HCURSOR
    None, // -11
    Some(FieldEntry {
        field: ClassField::Background,
        width: Width::DWord,
    }), // -10 GCL_HBRBACKGROUND
    None, // -9
    Some(FieldEntry {
        field: ClassField::MenuName,
        width: Width::Pointer,
    }), // -8 GCLP_MENUNAME
];

impl Registry {
    /// SetClassWord: the word at `index` in the class-extra area. Another process's window is
    /// refused, a negative index outright, an index past the extra area too.
    pub fn set_class_word(
        &mut self,
        window: &Window,
        caller: Owner,
        index: i32,
        value: u16,
    ) -> Result<u16, Failure> {
        if window.owner != caller {
            return Err(Failure::AccessDenied);
        }
        let base = self.classes.at(window.class).base;
        let extra = self.classes.at(base).cb_cls_extra;
        if index < 0 || index.checked_add(2).is_none_or(|end| end > extra) {
            return Err(Failure::InvalidIndex);
        }
        let old = self.read_extra_word(base, index as usize);
        self.write_extra_word(base, index as usize, value);
        self.propagate_extra_word(base, index as usize, value);
        Ok(old)
    }

    /// SetClassLong: the dword at `index` in the extra area (a negative index goes to the
    /// class-data hub, refused there when the field it names is wider than a dword — none is, on
    /// the 32-bit platform).
    #[allow(clippy::too_many_arguments)]
    pub fn set_class_long(
        &mut self,
        handles: &mut UserHandles,
        window: &Window,
        caller: Owner,
        index: i32,
        value: u32,
        menu: MenuArg,
        view: Option<&WindowView>,
        windows: &mut dyn Iterator<Item = WindowView>,
        notify: &mut dyn FnMut(&WindowView, WindowNotice),
    ) -> Result<u32, Failure> {
        if window.owner != caller {
            return Err(Failure::AccessDenied);
        }
        if index < 0 {
            let entry = index - GCLP_HICONSM;
            if entry < 0
                || FIELDS
                    .get(entry as usize)
                    .and_then(|f| *f)
                    .is_none_or(|f| f.width.size() > 4)
            {
                return Err(Failure::InvalidIndex);
            }
            return self.set_class_data(handles, window, index, value, menu, view, windows, notify);
        }
        let base = self.classes.at(window.class).base;
        let extra = self.classes.at(base).cb_cls_extra;
        if index.checked_add(4).is_none_or(|end| end > extra) {
            return Err(Failure::InvalidIndex);
        }
        let old = self.read_extra_dword(base, index as usize);
        self.write_extra_dword(base, index as usize, value);
        self.propagate_extra_dword(base, index as usize, value);
        Ok(old)
    }

    /// SetClassLongPtr: the same, without the 32-bit entry's width check on negative indexes.
    #[allow(clippy::too_many_arguments)]
    pub fn set_class_long_ptr(
        &mut self,
        handles: &mut UserHandles,
        window: &Window,
        caller: Owner,
        index: i32,
        value: u32,
        menu: MenuArg,
        view: Option<&WindowView>,
        windows: &mut dyn Iterator<Item = WindowView>,
        notify: &mut dyn FnMut(&WindowView, WindowNotice),
    ) -> Result<u32, Failure> {
        if window.owner != caller {
            return Err(Failure::AccessDenied);
        }
        if index < 0 {
            return self.set_class_data(handles, window, index, value, menu, view, windows, notify);
        }
        let base = self.classes.at(window.class).base;
        let extra = self.classes.at(base).cb_cls_extra;
        if index.checked_add(4).is_none_or(|end| end > extra) {
            return Err(Failure::InvalidIndex);
        }
        let old = self.read_extra_dword(base, index as usize);
        self.write_extra_dword(base, index as usize, value);
        self.propagate_extra_dword(base, index as usize, value);
        Ok(old)
    }

    /// The class-change hub for a negative `index`: the wndproc, the icon/cursor, the menu name,
    /// cbClsExtra, and the table-driven default. The old value is the answer.
    #[allow(clippy::too_many_arguments)]
    pub fn set_class_data(
        &mut self,
        handles: &mut UserHandles,
        window: &Window,
        index: i32,
        value: u32,
        menu: MenuArg,
        view: Option<&WindowView>,
        windows: &mut dyn Iterator<Item = WindowView>,
        notify: &mut dyn FnMut(&WindowView, WindowNotice),
    ) -> Result<u32, Failure> {
        match index {
            GCLP_WNDPROC => {
                let old =
                    core::mem::replace(&mut self.classes.at_mut(window.class).wnd_proc, value);
                Ok(old)
            }
            GCLP_HICON | GCLP_HICONSM | GCLP_HCURSOR => {
                let set = self.set_class_cursor(
                    handles,
                    window.class,
                    index,
                    value,
                    view,
                    windows,
                    notify,
                );
                if let Some(failure) = set.failure {
                    return Err(failure);
                }
                Ok(set.old)
            }
            GCLP_MENUNAME => {
                let class = window.class;
                let old = self.menu_value(class);
                let new = match menu {
                    MenuArg::None => MenuName::None,
                    MenuArg::Id(id) => MenuName::Id(id),
                    MenuArg::Text(units) => {
                        if units.is_empty() {
                            MenuName::None
                        } else if units.len() > MAX_MENU_NAME {
                            // A name that does not fit leaves the class unchanged.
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
                let client = if matches!(new, MenuName::Text { .. }) {
                    value
                } else {
                    0
                };
                self.classes.at_mut(class).menu_name = new;
                self.classes.at_mut(class).menu_client = client;
                Ok(old)
            }
            GCL_CBCLSEXTRA => {
                // cbClsExtra is changeable only on a 16-bit class; F2K registers none, so the
                // change is always refused.
                Err(Failure::InvalidParameter)
            }
            _ => {
                let entry = index - GCLP_HICONSM;
                if entry < 0 {
                    return Err(Failure::InvalidIndex);
                }
                let Some(field) = FIELDS.get(entry as usize).copied().flatten() else {
                    return Err(Failure::InvalidIndex);
                };
                let base = self.classes.at(window.class).base;
                let old = self.field_value(base, field.field);
                self.set_field_value(handles, base, field.field, value);
                // The same write propagates to every clone.
                let mut clone = self.classes.at(base).clones;
                while let Some(c) = clone {
                    self.set_field_value(handles, c, field.field, value);
                    clone = self.classes.at(c).next;
                }
                Ok(old)
            }
        }
    }

    fn read_extra_word(&self, id: ClassId, at: usize) -> u16 {
        let extra = &self.classes.at(id).extra;
        u16::from_le_bytes([extra[at], extra[at + 1]])
    }

    fn write_extra_word(&mut self, id: ClassId, at: usize, value: u16) {
        let extra = &mut self.classes.at_mut(id).extra;
        extra[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn read_extra_dword(&self, id: ClassId, at: usize) -> u32 {
        let extra = &self.classes.at(id).extra;
        u32::from_le_bytes([extra[at], extra[at + 1], extra[at + 2], extra[at + 3]])
    }

    pub(super) fn write_extra_dword(&mut self, id: ClassId, at: usize, value: u32) {
        let extra = &mut self.classes.at_mut(id).extra;
        extra[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn propagate_extra_word(&mut self, base: ClassId, at: usize, value: u16) {
        let mut clone = self.classes.at(base).clones;
        while let Some(c) = clone {
            self.write_extra_word(c, at, value);
            clone = self.classes.at(c).next;
        }
    }

    fn propagate_extra_dword(&mut self, base: ClassId, at: usize, value: u32) {
        let mut clone = self.classes.at(base).clones;
        while let Some(c) = clone {
            self.write_extra_dword(c, at, value);
            clone = self.classes.at(c).next;
        }
    }

    /// The value of the class field `field` of the class `id`, as the table reads it.
    fn field_value(&self, id: ClassId, field: ClassField) -> u32 {
        let class = self.classes.at(id);
        match field {
            ClassField::IconSm => self.cursors.handle_of(class.icon_sm),
            ClassField::Icon => self.cursors.handle_of(class.icon),
            ClassField::Cursor => self.cursors.handle_of(class.cursor),
            ClassField::Atom => class.atom as u32,
            ClassField::Style => class.style,
            ClassField::WndProc => class.wnd_proc,
            ClassField::CbClsExtra => class.cb_cls_extra as u32,
            ClassField::CbWndExtra => class.cb_wnd_extra as u32,
            ClassField::Module => class.module,
            ClassField::Background => class.background,
            ClassField::MenuName => class.menu_name.raw(),
        }
    }

    /// Set the class field `field` of the class `id` to `value`.
    fn set_field_value(
        &mut self,
        handles: &UserHandles,
        id: ClassId,
        field: ClassField,
        value: u32,
    ) {
        let class = self.classes.at_mut(id);
        match field {
            // The cursor slots are reached through the hub's special cases; this path keeps the
            // value's meaning for the table-driven default.
            ClassField::IconSm => {
                class.icon_sm = if value == 0 {
                    None
                } else {
                    self.cursors.validate(handles, value)
                }
            }
            ClassField::Icon => {
                class.icon = if value == 0 {
                    None
                } else {
                    self.cursors.validate(handles, value)
                }
            }
            ClassField::Cursor => {
                class.cursor = if value == 0 {
                    None
                } else {
                    self.cursors.validate(handles, value)
                }
            }
            ClassField::Atom => class.atom = value as u16,
            ClassField::Style => class.style = value,
            ClassField::WndProc => class.wnd_proc = value,
            ClassField::CbClsExtra => class.cb_cls_extra = value as i32,
            ClassField::CbWndExtra => class.cb_wnd_extra = value as i32,
            ClassField::Module => class.module = value,
            ClassField::Background => class.background = value,
            ClassField::MenuName => {
                class.menu_name = if value == 0 {
                    MenuName::None
                } else {
                    MenuName::Id(value as u16)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;
    use rtl::user::{CS_HREDRAW, CS_VREDRAW};
    use rtl::window::{GCL_HBRBACKGROUND, GCL_STYLE, GCW_ATOM};

    use super::*;
    use crate::win32k::class::testkit::*;

    /// SetClassLong on a negative index: the table-driven fields are read and written with their
    /// width, bogus or unmapped indexes fail with ERROR_INVALID_INDEX (1413), and the write
    /// propagates to every clone. GCL_CBCLSEXTRA is refused with ERROR_INVALID_PARAMETER (87)
    /// (it is changeable only on a 16-bit class).
    #[test]
    fn the_table_driven_class_data() {
        let registry = registry();
        let wc = wnd_class();
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let wnd = window(id);
        let noop = &mut noop as &mut dyn FnMut(&WindowView, WindowNotice);
        // GCL_STYLE (-26, a dword): the old style is answered.
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCL_STYLE,
                0x55,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, CS_HREDRAW | CS_VREDRAW);
        assert_eq!(registry.classes.at(id).style, 0x55);
        // GCW_ATOM (-32, a word).
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCW_ATOM,
                0x1234,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, atom as u32);
        assert_eq!(registry.classes.at(id).atom, 0x1234);
        // GCL_HBRBACKGROUND (-10) and GCL_HMODULE (-16).
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCL_HBRBACKGROUND,
                0x99,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, 6);
        assert_eq!(registry.classes.at(id).background, 0x99);
        // Bogus and unmapped indexes: 1413.
        for index in [-33, -35, -21, -1] {
            let err = registry
                .set_class_long(
                    &wnd,
                    OWNER,
                    index,
                    0,
                    MenuArg::None,
                    None,
                    &mut no_views(),
                    noop,
                )
                .unwrap_err();
            assert_eq!(err, Failure::InvalidIndex, "index {index}");
            assert_eq!(err.code(), 1413);
        }
        // GCL_CBCLSEXTRA: 87.
        let err = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCL_CBCLSEXTRA,
                4,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap_err();
        assert_eq!(err, Failure::InvalidParameter);
        assert_eq!(err.code(), 87);
        // GCLP_WNDPROC (-24): the old wndproc is answered.
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_WNDPROC,
                0x777,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, 0x0040_1000);
        assert_eq!(registry.classes.at(id).wnd_proc, 0x777);
        // The same write propagates to a clone.
        let mut other = Window {
            class: id,
            owner: OWNER,
            desktop: DESKTOP + 1,
        };
        assert!(registry.reference_class(id, &mut other));
        let clone = other.class;
        assert_ne!(clone, id);
        registry
            .set_class_long(
                &wnd,
                OWNER,
                GCL_STYLE,
                0xAA,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(
            registry.classes.at(clone).style,
            0xAA,
            "the clone got the write too"
        );
    }

    /// SetClassWord/SetClassLong on a positive index write the class-extra area: another
    /// process's window is refused with ERROR_ACCESS_DENIED (5), a negative index for the word
    /// entry or an index past the extra area with ERROR_INVALID_INDEX (1413), and the old value
    /// is answered.
    #[test]
    fn the_extra_area_writes() {
        let registry = registry();
        let mut wc = wnd_class();
        wc.cb_cls_extra = 8;
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let wnd = window(id);
        // Another process's window: 5.
        let foreign = Window {
            class: id,
            owner: OTHER_OWNER,
            desktop: DESKTOP,
        };
        let err = registry
            .set_class_long(
                &foreign,
                OWNER,
                0,
                1,
                MenuArg::None,
                None,
                &mut no_views(),
                &mut |_, _| {},
            )
            .unwrap_err();
        assert_eq!(err, Failure::AccessDenied);
        assert_eq!(err.code(), 5);
        let err = registry.set_class_word(&foreign, OWNER, 0, 1).unwrap_err();
        assert_eq!(err, Failure::AccessDenied);
        // The dword at 0, then the old value back.
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                0,
                0xAABBCCDD,
                MenuArg::None,
                None,
                &mut no_views(),
                &mut |_, _| {},
            )
            .unwrap();
        assert_eq!(old, 0);
        assert_eq!(registry.read_extra_dword(id, 0), 0xAABBCCDD);
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                0,
                0x11223344,
                MenuArg::None,
                None,
                &mut no_views(),
                &mut |_, _| {},
            )
            .unwrap();
        assert_eq!(old, 0xAABBCCDD);
        // The word at 6 fits (6 + 2 <= 8), at 8 does not; a negative word index is refused
        // outright.
        assert_eq!(registry.set_class_word(&wnd, OWNER, 6, 0xBEEF).unwrap(), 0);
        assert_eq!(registry.read_extra_word(id, 6), 0xBEEF);
        let err = registry.set_class_word(&wnd, OWNER, 8, 0).unwrap_err();
        assert_eq!(err, Failure::InvalidIndex);
        let err = registry.set_class_word(&wnd, OWNER, -1, 0).unwrap_err();
        assert_eq!(err, Failure::InvalidIndex);
        let err = registry
            .set_class_long(
                &wnd,
                OWNER,
                6,
                0,
                MenuArg::None,
                None,
                &mut no_views(),
                &mut |_, _| {},
            )
            .unwrap_err();
        assert_eq!(err, Failure::InvalidIndex, "6 + 4 > 8");
    }

    /// SetClassLong, SetClassLongPtr and SetClassWord at an index near i32::MAX (0x7FFFFFFE):
    /// past the extra area, ERROR_INVALID_INDEX (1413), not an overflow.
    #[test]
    fn an_index_at_i32s_end_is_past_the_extra_area() {
        let registry = registry();
        let mut wc = wnd_class();
        wc.cb_cls_extra = 8;
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let wnd = window(id);
        for index in [0x7FFF_FFFE, i32::MAX] {
            let err = registry
                .set_class_long(
                    &wnd,
                    OWNER,
                    index,
                    0,
                    MenuArg::None,
                    None,
                    &mut no_views(),
                    &mut |_, _| {},
                )
                .unwrap_err();
            assert_eq!(err, Failure::InvalidIndex);
            assert_eq!(err.code(), 1413);
            let Fixture { registry, handles } = &mut *registry;
            let err = registry
                .set_class_long_ptr(
                    handles,
                    &wnd,
                    OWNER,
                    index,
                    0,
                    MenuArg::None,
                    None,
                    &mut no_views(),
                    &mut |_, _| {},
                )
                .unwrap_err();
            assert_eq!(err, Failure::InvalidIndex);
            let err = registry.set_class_word(&wnd, OWNER, index, 0).unwrap_err();
            assert_eq!(err, Failure::InvalidIndex);
        }
    }

    /// The menu-name change copies the new name into the record (a string is copied, an empty
    /// string becomes none, an integer id is kept as a value), frees the old string copy, and
    /// answers the old value; a name that does not fit leaves the class unchanged.
    #[test]
    fn the_menu_name_change_copies() {
        let registry = registry();
        let wc = wnd_class();
        let atom = register(registry, Name::Text(&wide("Foo")), &wc, compat40()).unwrap();
        let id = registry.class_ptr(atom, OWNER, MODULE).unwrap();
        let wnd = window(id);
        let noop = &mut noop as &mut dyn FnMut(&WindowView, WindowNotice);
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_MENUNAME,
                0,
                MenuArg::Text(&wide("File")),
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, 0, "the old value was none");
        match registry.classes.at(id).menu_name {
            MenuName::Text { len, units: stored } => {
                assert_eq!(len, 4);
                assert_eq!(&stored[..4], &wide("File")[..]);
            }
            other => panic!("{other:?}"),
        }
        // An empty string clears it, an id is stored as a value.
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_MENUNAME,
                0,
                MenuArg::Text(&[]),
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, 0);
        assert_eq!(registry.classes.at(id).menu_name, MenuName::None);
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_MENUNAME,
                0,
                MenuArg::Id(7),
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, 0);
        assert_eq!(registry.classes.at(id).menu_name, MenuName::Id(7));
        let old = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_MENUNAME,
                0,
                MenuArg::None,
                None,
                &mut no_views(),
                noop,
            )
            .unwrap();
        assert_eq!(old, 7, "the old id");
        assert_eq!(registry.classes.at(id).menu_name, MenuName::None);
        // A name that does not fit: the class is unchanged.
        let long = vec![b'x' as u16; MAX_MENU_NAME + 1];
        let err = registry
            .set_class_long(
                &wnd,
                OWNER,
                GCLP_MENUNAME,
                0,
                MenuArg::Text(&long),
                None,
                &mut no_views(),
                noop,
            )
            .unwrap_err();
        assert_eq!(err, Failure::OutOfMemory);
        assert_eq!(registry.classes.at(id).menu_name, MenuName::None);
    }
}
