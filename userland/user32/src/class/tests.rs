//! The window classes' host tests: registration, unregistration, class information and data.

use rtl::icon::RT_CURSOR;
use rtl::winerror::{
    ERROR_CLASS_ALREADY_EXISTS,
    ERROR_CLASS_DOES_NOT_EXIST,
    ERROR_CLASS_HAS_WINDOWS,
    ERROR_INVALID_INDEX,
};

use super::*;
use crate::cursor::stock;
use crate::imports::host::{procedure, wm, LAST_ERROR};

const UNSET: u32 = 0xF2F2_F2F2;

fn last_error() -> u32 {
    LAST_ERROR.with(|error| error.get())
}

fn arm() {
    LAST_ERROR.with(|error| error.set(UNSET));
}

fn proc(_: u32, _: u32, _: u32, _: i32) -> i32 {
    0
}

fn class_a(name: &core::ffi::CStr) -> WndClass {
    WndClass {
        style: 3,
        wnd_proc: procedure(proc) as usize,
        instance: 0x40_0000,
        cursor: stock(32512, RT_CURSOR),
        background: 6,
        class_name: name.as_ptr() as usize,
        ..WndClass::default()
    }
}

/// An integer atom, or '#' and digits alone, is an integer name; another string is not.
#[test]
fn integer_names() {
    let wide = |text: &str| -> std::vec::Vec<u16> { text.encode_utf16().chain([0]).collect() };
    for (text, integer) in [("#123", true), ("#0", true), ("#", false), ("#12a", false)] {
        let units = wide(text);
        // SAFETY: a NUL-terminated string.
        assert_eq!(
            unsafe { integer_name(units.as_ptr() as usize) },
            integer,
            "{text}"
        );
    }
    // SAFETY: an integer atom, not read.
    assert!(unsafe { integer_name(123) });
}

/// The narrow form reaches the kernel wide, its stock cursor as it is; the atom comes back
/// with the last error 2; a second registration of the name is 1410.
///
/// Pins: user32.RegisterClassA, user32.RegisterClassW
#[test]
fn registration_answers_the_atom() {
    // The tests' strings live in the host's address space: the class names go through
    // pointers the stand-ins read as such.
    let class = class_a(c"F2KGuiClass");
    arm();
    // SAFETY: a WNDCLASSA of the tests' own, its name NUL-terminated.
    let atom = unsafe { register_class_a(&class) };
    assert_ne!(atom, 0);
    assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
    let held = wm(|wm| wm.classes[0].clone());
    assert_eq!(
        held.name,
        "F2KGuiClass".encode_utf16().collect::<std::vec::Vec<_>>()
    );
    assert_eq!(held.class.cursor, class.cursor);
    assert_ne!(class.cursor, 0);
    assert_eq!(held.class.style, 3);
    arm();
    // SAFETY: as above.
    assert_eq!(unsafe { register_class_a(&class) }, 0);
    assert_eq!(last_error(), ERROR_CLASS_ALREADY_EXISTS);
    let wide: std::vec::Vec<u16> = "F2KGuiClass\0".encode_utf16().collect();
    let mut class_w = class;
    class_w.class_name = wide.as_ptr() as usize;
    // SAFETY: a WNDCLASSW of the tests' own.
    assert_eq!(unsafe { register_class_w(&class_w) }, 0);
    assert_eq!(last_error(), ERROR_CLASS_ALREADY_EXISTS);
}

/// The extended forms check their size first.
///
/// Pins: user32.RegisterClassExA, user32.RegisterClassExW
#[test]
fn the_extended_forms_check_their_size() {
    let base = class_a(c"F2KGuiClassEx");
    let mut class = WndClassEx::of(&base);
    // SAFETY: a WNDCLASSEXA of the tests' own.
    assert_ne!(unsafe { register_class_ex_a(&class) }, 0);
    let wide: std::vec::Vec<u16> = "F2KGuiClassExW\0".encode_utf16().collect();
    class.class_name = wide.as_ptr() as usize;
    class.cb_size = 40;
    arm();
    // SAFETY: a WNDCLASSEXW of the tests' own.
    assert_eq!(unsafe { register_class_ex_w(&class) }, 0);
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    class.cb_size = core::mem::size_of::<WndClassEx>() as u32;
    // SAFETY: as above.
    assert_ne!(unsafe { register_class_ex_w(&class) }, 0);
}

/// GetClassInfo by atom or by name answers the atom and the class's fields, the name the
/// caller's; a class there is none of is 1411.
///
/// Pins: user32.GetClassInfoA, user32.GetClassInfoW
#[test]
fn class_info_reads_the_class_back() {
    let class = class_a(c"F2KGuiClass");
    // SAFETY: a WNDCLASSA of the tests' own.
    let atom = unsafe { register_class_a(&class) };
    let mut out = WndClass::default();
    // SAFETY: an atom, and the tests' own structure.
    let answer = unsafe { get_class_info_a(0x40_0000, atom as usize as *const u8, &mut out) };
    assert_eq!(answer, u32::from(atom));
    assert_eq!(
        (out.style, out.wnd_proc, out.background, out.class_name),
        (3, class.wnd_proc, 6, atom as usize)
    );
    // SAFETY: the tests' own structure, a name string.
    let answer = unsafe { get_class_info_a(0x40_0000, c"F2KGuiClass".as_ptr().cast(), &mut out) };
    assert_eq!(answer, u32::from(atom), "the atom, by name too");
    arm();
    // SAFETY: an atom no class has.
    let answer = unsafe { get_class_info_w(0x40_0000, 0x7FFF as *const u16, &mut out) };
    assert_eq!((answer, last_error()), (0, ERROR_CLASS_DOES_NOT_EXIST));
}

/// UnregisterClass: TRUE, then 1411; a class with windows is 1412.
///
/// Pins: user32.UnregisterClassA, user32.UnregisterClassW
#[test]
fn unregistration_reports_its_errors() {
    let class = class_a(c"F2KGuiClass");
    // SAFETY: a WNDCLASSA of the tests' own.
    let atom = unsafe { register_class_a(&class) };
    wm(|wm| wm.classes[0].windows = 1);
    arm();
    assert_eq!(
        unregister_class_w(atom as usize as *const u16, 0x40_0000),
        0
    );
    assert_eq!(last_error(), ERROR_CLASS_HAS_WINDOWS);
    wm(|wm| wm.classes[0].windows = 0);
    // SAFETY: a NUL-terminated name.
    assert_eq!(
        unsafe { unregister_class_a(c"F2KGuiClass".as_ptr().cast(), 0x40_0000) },
        1
    );
    // SAFETY: an atom.
    assert_eq!(
        unsafe { unregister_class_a(atom as usize as *const u8, 0x40_0000) },
        0
    );
    assert_eq!(last_error(), ERROR_CLASS_DOES_NOT_EXIST);
}

/// GetClassInfoEx: the class's atom by name too, its menu name the class's own copy in the
/// caller's form (never the string registered), cbSize left as the caller set it; 1411 for a
/// class there is none of.
///
/// Pins: user32.GetClassInfoExW, user32.GetClassInfoExA
#[test]
fn class_info_ex_answers_the_copies() {
    let name: std::vec::Vec<u16> = "F2KGuiClassInfo\0".encode_utf16().collect();
    let menu: std::vec::Vec<u16> = "F2KMenu\0".encode_utf16().collect();
    let class = WndClassEx {
        cb_size: core::mem::size_of::<WndClassEx>() as u32,
        style: 3,
        wnd_proc: procedure(proc) as usize,
        cb_cls_extra: 8,
        instance: 0x40_0000,
        menu_name: menu.as_ptr() as usize,
        class_name: name.as_ptr() as usize,
        ..WndClassEx::default()
    };
    // SAFETY: a WNDCLASSEXW of the tests' own.
    let atom = unsafe { register_class_ex_w(&class) };
    assert_ne!(atom, 0);
    let mut out = WndClassEx::default();
    // SAFETY: the tests' own name and structure.
    let answer = unsafe { get_class_info_ex_w(0x40_0000, name.as_ptr(), &mut out) };
    assert_eq!(answer, u32::from(atom));
    assert_eq!((out.cb_size, out.style, out.cb_cls_extra), (0, 3, 8));
    assert_eq!(out.wnd_proc, class.wnd_proc);
    assert_eq!(out.class_name, name.as_ptr() as usize);
    assert_ne!(out.menu_name, class.menu_name, "a copy");
    // SAFETY: the copy the class keeps, NUL-terminated.
    let copy = unsafe { rtl::cstr::units_until_nul(out.menu_name as *const u16) };
    assert_eq!(copy, &menu[..7]);
    let mut narrow = WndClassEx::default();
    // SAFETY: the tests' own name and structure.
    let answer =
        unsafe { get_class_info_ex_a(0x40_0000, c"F2KGuiClassInfo".as_ptr().cast(), &mut narrow) };
    assert_eq!(answer, u32::from(atom));
    // SAFETY: the narrow copy the class keeps, NUL-terminated.
    let text = unsafe { core::ffi::CStr::from_ptr(narrow.menu_name as *const _) };
    assert_eq!(text, c"F2KMenu");
    arm();
    let none: std::vec::Vec<u16> = "F2KGuiClassNone\0".encode_utf16().collect();
    // SAFETY: as above.
    assert_eq!(
        unsafe { get_class_info_ex_w(0x40_0000, none.as_ptr(), &mut out) },
        0
    );
    assert_eq!(last_error(), ERROR_CLASS_DOES_NOT_EXIST);
}

/// GetClassLong and SetClassLong: the extra bytes by offset (a dword straddling their end
/// 1413), the fields by GCL_ index (the previous value answered), a wide procedure as a handle
/// naming it to the narrow form; 1400 for no window.
///
/// Pins: user32.GetClassLongW, user32.GetClassLongA, user32.SetClassLongW,
/// user32.SetClassLongA
#[test]
fn class_longs_and_extra_bytes() {
    let name: std::vec::Vec<u16> = "F2KGuiClassLong\0".encode_utf16().collect();
    let class = WndClassEx {
        cb_size: core::mem::size_of::<WndClassEx>() as u32,
        style: 3,
        wnd_proc: procedure(proc) as usize,
        cb_cls_extra: 8,
        instance: 0x40_0000,
        background: 6,
        class_name: name.as_ptr() as usize,
        ..WndClassEx::default()
    };
    // SAFETY: a WNDCLASSEXW of the tests' own.
    let atom = unsafe { register_class_ex_w(&class) };
    let window = wm(|wm| {
        wm.windows.push(crate::imports::host::HostWindow {
            handle: 0x44,
            atom,
            parent: crate::imports::host::DESKTOP_WINDOW,
            alive: true,
            ..Default::default()
        });
        0x44
    });
    arm();
    assert_eq!(get_class_long_w(window, GCL_STYLE), 3);
    assert_eq!(get_class_long_a(window, GCL_CBCLSEXTRA), 8);
    assert_eq!(get_class_long_w(window, GCL_HBRBACKGROUND), 6);
    assert_eq!(get_class_long_w(window, GCW_ATOM), u32::from(atom));
    assert_eq!(get_class_long_w(window, GCL_WNDPROC), class.wnd_proc as u32);
    assert_ne!(get_class_long_a(window, GCL_WNDPROC), class.wnd_proc as u32);
    // SAFETY: no pointers among the values.
    unsafe {
        assert_eq!(set_class_long_w(window, 0, 0x1122_3344), 0);
        assert_eq!(set_class_long_a(window, 4, 0x5566_7788), 0);
        assert_eq!(set_class_long_w(window, GCL_STYLE, 2), 3);
    }
    assert_eq!(get_class_long_w(window, 2), 0x7788_1122);
    assert_eq!(last_error(), UNSET);
    assert_eq!(get_class_long_a(window, 5), 0);
    assert_eq!(last_error(), ERROR_INVALID_INDEX);
    arm();
    assert_eq!(get_class_long_w(window, -100), 0);
    assert_eq!(last_error(), ERROR_INVALID_INDEX);
    arm();
    assert_eq!(get_class_long_w(0, GCL_STYLE), 0);
    assert_eq!(last_error(), 1400);
}

/// GetClassName: the name, narrow or wide, cut to the buffer; 1400 for a dead window.
///
/// Pins: user32.GetClassNameA, user32.GetClassNameW
#[test]
fn class_names_come_back_in_either_form() {
    let class = class_a(c"F2KGuiClass");
    // SAFETY: a WNDCLASSA of the tests' own.
    let atom = unsafe { register_class_a(&class) };
    let window = wm(|wm| {
        wm.windows.push(crate::imports::host::HostWindow {
            handle: 0x40,
            atom,
            proc: 0,
            rect: Default::default(),
            style: 0,
            ex_style: 0,
            parent: crate::imports::host::DESKTOP_WINDOW,
            visible: false,
            alive: true,
            update: None,
            ..Default::default()
        });
        0x40
    });
    let mut narrow = [0xCCu8; 64];
    // SAFETY: the tests' own buffer.
    assert_eq!(
        unsafe { get_class_name_a(window, narrow.as_mut_ptr(), 64) },
        11
    );
    assert_eq!(&narrow[..12], b"F2KGuiClass\0");
    // SAFETY: as above, five bytes of it.
    assert_eq!(
        unsafe { get_class_name_a(window, narrow.as_mut_ptr(), 5) },
        4
    );
    assert_eq!(&narrow[..5], b"F2KG\0");
    let mut wide = [0xCCCCu16; 64];
    assert_eq!(get_class_name_w(window, wide.as_mut_ptr(), 64), 11);
    assert_eq!(wide[11], 0);
    arm();
    assert_eq!(get_class_name_w(0x7FFF_FFFC, wide.as_mut_ptr(), 64), 0);
    assert_eq!(last_error(), 1400);
}
