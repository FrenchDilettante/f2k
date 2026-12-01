//! The window classes: the RegisterClass family, UnregisterClass, GetClassInfo, GetClassInfoEx
//! and GetClassName, GetClassLong and SetClassLong, each over its win32k service ([`imports`]);
//! and the stock cursors LoadCursor answers.
//!
//! The wide forms hand the caller's names to the kernel as they are; the narrow ones convert the
//! class name and the menu name to UTF-16 first (an integer atom or menu id goes as it is). A
//! registration is 4.0-compatible (MSVC 6 links its programs for subsystem 4.0). The kernel answers
//! the class decisions' Win32 errors themselves, which [`crate::window_error`] hands on as they
//! are.
//!
//! A class's string menu name is kept in the process twice, wide and narrow, in one block of
//! user32's own ([`menu_copies`]), as Windows 2000's class keeps its client-side copies: the window
//! manager holds the name and the block's address, and GetClassInfo, GetClassInfoEx and
//! GetClassLong answer the copy of the caller's form, never the string the registration was handed
//! (the guiclass capture). A class's procedure answers a caller of the other form as a handle
//! naming it, as GetWindowLong answers a window's ([`procedure::value_for`]); GetClassLong reads
//! the class's fields and extra bytes through NtUserQueryWindow, as GetWindowLong reads the
//! window's.

use rtl::edge::In;
use rtl::window::{
    GCL_CBCLSEXTRA,
    GCL_CBWNDEXTRA,
    GCL_HBRBACKGROUND,
    GCL_HCURSOR,
    GCL_HICON,
    GCL_HICONSM,
    GCL_HMODULE,
    GCL_MENUNAME,
    GCL_STYLE,
    GCL_WNDPROC,
    GCW_ATOM,
    REGISTER_ANSI_PROC,
    REGISTER_WIN40_COMPAT,
};

use crate::imports::{self, UserBuffer};
use crate::procedure::{self, Procedure};
use crate::{caller_bytes_mut, failed, failed_with, NameA, Out, ERROR_INVALID_PARAMETER};

/// WNDCLASSA and WNDCLASSW (40 bytes): a class as RegisterClass takes it, its two names narrow or
/// wide as the call is.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WndClass {
    pub style: u32,
    pub wnd_proc: usize,
    pub cb_cls_extra: i32,
    pub cb_wnd_extra: i32,
    pub instance: usize,
    pub icon: usize,
    pub cursor: usize,
    pub background: usize,
    pub menu_name: usize,
    pub class_name: usize,
}

/// WNDCLASSEXA and WNDCLASSEXW (48 bytes): WNDCLASS with its size first and the small icon last;
/// the wide form is what win32k's class services take.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WndClassEx {
    pub cb_size: u32,
    pub style: u32,
    pub wnd_proc: usize,
    pub cb_cls_extra: i32,
    pub cb_wnd_extra: i32,
    pub instance: usize,
    pub icon: usize,
    pub cursor: usize,
    pub background: usize,
    pub menu_name: usize,
    pub class_name: usize,
    pub icon_sm: usize,
}

// The pointers and handles are the platform's pointer size: on x86, Windows 2000's layouts (the
// host tests' structures are wider, with their own addresses in them).
#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<WndClass>() == 40);
    assert!(core::mem::size_of::<WndClassEx>() == 48);
    assert!(core::mem::offset_of!(WndClassEx, class_name) == 40);
};

/// The structure win32k's class services take.
pub type WndClassExW = WndClassEx;

impl WndClassEx {
    /// The WNDCLASSEX form of `class`: its fields, the size the extended form's, no small icon.
    fn of(class: &WndClass) -> WndClassEx {
        WndClassEx {
            cb_size: core::mem::size_of::<WndClassEx>() as u32,
            style: class.style,
            wnd_proc: class.wnd_proc,
            cb_cls_extra: class.cb_cls_extra,
            cb_wnd_extra: class.cb_wnd_extra,
            instance: class.instance,
            icon: class.icon,
            cursor: class.cursor,
            background: class.background,
            menu_name: class.menu_name,
            class_name: class.class_name,
            icon_sm: 0,
        }
    }
}

/// The longest class name the services answer, its terminator included: an atom's name, or '#'
/// and an integer atom's digits.
const CLASS_NAME_UNITS: usize = 130;

// ERROR_FILE_NOT_FOUND: what a registration leaves as the last error.
// ERROR_NOACCESS: a buffer the call cannot reach.
use rtl::winerror::ERROR_NOACCESS;
use rtl::winerror::{ERROR_FILE_NOT_FOUND, ERROR_INVALID_INDEX};

// --- Registration --------------------------------------------------------------------------------

/// The registration of `class`, its two names already as the service takes them (`name` the class
/// name's), through the narrow entry point when `ansi` (its procedure takes the narrow forms of the
/// messages): the atom, the last error ERROR_FILE_NOT_FOUND for a string name (as every such
/// registration the captures show leaves it; a name written as an integer atom, "#123", leaves it
/// alone: guiclass `intname`); 0 with the class decision's error. A string menu name goes to the
/// window manager as the copies the class keeps ([`menu_copies`]), freed when the registration
/// fails.
///
/// # Safety
///
/// The class's menu name is an integer or a NUL-terminated UTF-16 string the call may read.
unsafe fn register(mut class: WndClassEx, name: usize, ansi: bool) -> u16 {
    class.cb_size = core::mem::size_of::<WndClassEx>() as u32;
    class.class_name = name;
    let mut copies = None;
    if class.menu_name >> 16 != 0 {
        // SAFETY: the caller's contract: a NUL-terminated string.
        let units = unsafe { rtl::cstr::units_until_nul(class.menu_name as *const u16) };
        if !units.is_empty() {
            let Some(block) = menu_copies(units) else {
                return failed(crate::ERROR_NOT_ENOUGH_MEMORY).unwrap_or(0);
            };
            class.menu_name = block;
            copies = Some(block);
        }
    }
    match failed_with(
        imports::register_class(
            &class,
            name,
            REGISTER_WIN40_COMPAT | if ansi { REGISTER_ANSI_PROC } else { 0 },
            0,
        ),
        crate::window_error,
    ) {
        Some(atom) => {
            // SAFETY: the class name, a NUL-terminated UTF-16 string when no integer (the
            // caller's).
            if !unsafe { integer_name(name) } {
                imports::set_last_error(ERROR_FILE_NOT_FOUND);
            }
            atom
        }
        None => {
            if let Some(block) = copies {
                imports::local_free(block);
            }
            0
        }
    }
}

/// Whether the class name `name` is an integer atom, or a string of '#' and decimal digits alone
/// (an integer atom's written form).
///
/// # Safety
///
/// `name` is an integer atom or the address of a NUL-terminated UTF-16 string.
unsafe fn integer_name(name: usize) -> bool {
    if name >> 16 == 0 {
        return true;
    }
    // SAFETY: the caller's contract: a NUL-terminated string.
    let units = unsafe { rtl::cstr::units_until_nul(name as *const u16) };
    matches!(units, [hash, digits @ ..] if *hash == u16::from(b'#')
        && !digits.is_empty()
        && digits.iter().all(|&unit| (u16::from(b'0')..=u16::from(b'9')).contains(&unit)))
}

/// A string menu name's two copies, as a class keeps them in the process: one fixed block holding
/// the name's UTF-16 units and their terminator, then its narrow form (the ANSI code page's) and
/// its terminator. The block's address is the wide copy's, which the window manager keeps as the
/// class's menu name; the narrow copy follows it ([`narrow_menu`]). None when there is no room.
fn menu_copies(units: &[u16]) -> Option<usize> {
    let wide = 2 * (units.len() + 1);
    // A double-byte code page's narrow form takes at most two bytes a unit.
    let narrow = 2 * units.len() + 1;
    let block = imports::local_alloc(imports::LMEM_FIXED | imports::LMEM_ZEROINIT, wide + narrow)?;
    // SAFETY: the fixed block just allocated, zeroed, named by nothing else yet.
    let mut fixed = unsafe { imports::LocalFixed::<u8>::new(block) }?;
    let bytes = fixed.as_mut_slice();
    for (at, unit) in units.iter().enumerate() {
        bytes[2 * at..2 * at + 2].copy_from_slice(&unit.to_le_bytes());
    }
    let written = imports::unicode_to_multi_byte(&mut bytes[wide..wide + narrow - 1], units);
    bytes[wide + written] = 0;
    Some(block)
}

/// The menu name a caller of the narrow (`ansi`) or wide form is answered for the window manager's
/// `value`: none or an integer id as it is, a string as the copy of the caller's form
/// ([`menu_copies`]: the wide one is the block's start, the narrow one follows its terminator).
fn menu_for(value: usize, ansi: bool) -> usize {
    if value >> 16 == 0 || !ansi {
        return value;
    }
    // SAFETY: a string menu name the window manager holds is a block menu_copies made: its wide
    // copy, NUL-terminated, first.
    let units = unsafe { rtl::cstr::units_until_nul(value as *const u16) };
    value + 2 * (units.len() + 1)
}

/// A narrow class's registration: its class name and menu name converted, then [`register`].
///
/// # Safety
///
/// The class's names are integers or NUL-terminated strings, as for the platform's.
unsafe fn register_a(mut class: WndClassEx) -> u16 {
    let names = [class.class_name, class.menu_name].map(|name| name as *const u8);
    // SAFETY: the caller's contract.
    let [name, menu] = names.map(|name| unsafe { NameA::new(name) });
    name.with_wide(|name| {
        menu.with_wide(|menu| {
            class.menu_name = menu;
            // SAFETY: the menu name converted: an integer or a NUL-terminated string.
            unsafe { register(class, name, true) }
        })
    })
    .flatten()
    .unwrap_or(0)
}

/// RegisterClassW: the class registered; its atom, or 0 with the last error (1410 for a class of
/// that name and module already registered).
///
/// # Safety
///
/// The caller's WNDCLASSW, as for the platform's.
#[unsafe(export_name = "f2k_export_RegisterClassW")]
pub unsafe extern "system" fn register_class_w(class: *const WndClass) -> u16 {
    // SAFETY: the caller's structure.
    let class = unsafe { In::new(class) }.read();
    // SAFETY: the caller's contract, for the class's menu name.
    unsafe { register(WndClassEx::of(&class), class.class_name, false) }
}

/// RegisterClassA: RegisterClassW's, the class's names converted first.
///
/// # Safety
///
/// The caller's WNDCLASSA, as for the platform's.
#[unsafe(export_name = "f2k_export_RegisterClassA")]
pub unsafe extern "system" fn register_class_a(class: *const WndClass) -> u16 {
    // SAFETY: the caller's structure.
    let class = unsafe { In::new(class) }.read();
    // SAFETY: the caller's contract, for the class's names.
    unsafe { register_a(WndClassEx::of(&class)) }
}

/// RegisterClassExW: RegisterClassW's, with the small icon; ERROR_INVALID_PARAMETER for a cbSize
/// that is not the structure's.
///
/// # Safety
///
/// The caller's WNDCLASSEXW, as for the platform's.
#[unsafe(export_name = "f2k_export_RegisterClassExW")]
pub unsafe extern "system" fn register_class_ex_w(class: *const WndClassEx) -> u16 {
    // SAFETY: the caller's structure.
    let class = unsafe { In::new(class) }.read();
    if class.cb_size as usize != core::mem::size_of::<WndClassEx>() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    // SAFETY: the caller's contract, for the class's menu name.
    unsafe { register(class, class.class_name, false) }
}

/// RegisterClassExA: RegisterClassExW's, the class's names converted first.
///
/// # Safety
///
/// The caller's WNDCLASSEXA, as for the platform's.
#[unsafe(export_name = "f2k_export_RegisterClassExA")]
pub unsafe extern "system" fn register_class_ex_a(class: *const WndClassEx) -> u16 {
    // SAFETY: the caller's structure.
    let class = unsafe { In::new(class) }.read();
    if class.cb_size as usize != core::mem::size_of::<WndClassEx>() {
        return failed(ERROR_INVALID_PARAMETER).unwrap_or(0);
    }
    // SAFETY: the caller's contract, for the class's names.
    unsafe { register_a(class) }
}

// --- user32's own classes ------------------------------------------------------------------------

mod system;
pub use system::*;

// --- Unregistration ------------------------------------------------------------------------------

/// UnregisterClass's core over the name as the service takes it: TRUE, or FALSE with the
/// kernel's error (1411 for no such class, 1412 for a class that still has windows).
fn unregister(name: usize, instance: usize) -> u32 {
    crate::answered(imports::unregister_class(name, instance)).is_some() as u32
}

/// UnregisterClassW: the class of the module unregistered (by name or atom).
#[unsafe(export_name = "f2k_export_UnregisterClassW")]
pub extern "system" fn unregister_class_w(name: *const u16, instance: usize) -> u32 {
    unregister(name as usize, instance)
}

/// UnregisterClassA: UnregisterClassW's, the name converted first.
///
/// # Safety
///
/// `name` is an atom or a NUL-terminated string, as for the platform's.
#[unsafe(export_name = "f2k_export_UnregisterClassA")]
pub unsafe extern "system" fn unregister_class_a(name: *const u8, instance: usize) -> u32 {
    // SAFETY: the caller's contract.
    let name = unsafe { NameA::new(name) };
    name.with_wide(|name| unregister(name, instance))
        .unwrap_or(0)
}

// --- Class information ---------------------------------------------------------------------------

/// GetClassInfoEx's core over the name as the service takes it (`raw` the caller's, which the
/// answer names), for a caller of the narrow (`ansi`) or wide form: the class's fields, its
/// procedure and menu name in the caller's form, its small icon none when the window manager made
/// it, and its atom; none with 1411 for a class the module does not see (a NULL module looks
/// among user32's and the system's). user32's own classes are registered first, when the process
/// has not created a window yet: Windows 2000's are there from the process's connection on.
fn class_info_ex(
    instance: usize,
    name: usize,
    raw: usize,
    ansi: bool,
) -> Option<(WndClassEx, u16)> {
    register_system_classes();
    let mut class = WndClassEx {
        cb_size: core::mem::size_of::<WndClassEx>() as u32,
        ..WndClassEx::default()
    };
    let answer = failed_with(
        imports::class_info(instance, name, &mut class),
        crate::window_error,
    )?;
    let proc = Procedure {
        address: class.wnd_proc as u32,
        ansi: answer & rtl::window::CLASS_INFO_ANSI_PROC != 0,
    };
    class.wnd_proc = procedure::value_for(proc, ansi) as usize;
    class.menu_name = menu_for(class.menu_name, ansi);
    class.class_name = raw;
    Some((class, answer as u16))
}

/// GetClassInfo's core: GetClassInfoEx's fields into the caller's WNDCLASS; the class's atom.
fn class_info(
    instance: usize,
    name: usize,
    raw: usize,
    ansi: bool,
    out: &mut Out<'_, WndClass>,
) -> u32 {
    let Some((class, atom)) = class_info_ex(instance, name, raw, ansi) else {
        return 0;
    };
    out.set(WndClass {
        style: class.style,
        wnd_proc: class.wnd_proc,
        cb_cls_extra: class.cb_cls_extra,
        cb_wnd_extra: class.cb_wnd_extra,
        instance: class.instance,
        icon: class.icon,
        cursor: class.cursor,
        background: class.background,
        menu_name: class.menu_name,
        class_name: raw,
    });
    u32::from(atom)
}

/// GetClassInfoEx's answer into the caller's WNDCLASSEX: every field but cbSize, which is left as
/// the caller set it (the capture's cbSize of 0 is answered and kept); the class's atom.
fn put_class_info_ex(
    instance: usize,
    name: usize,
    raw: usize,
    ansi: bool,
    out: &mut Out<'_, WndClassEx>,
) -> u32 {
    let Some((class, atom)) = class_info_ex(instance, name, raw, ansi) else {
        return 0;
    };
    out.set(WndClassEx {
        cb_size: out.get().cb_size,
        ..class
    });
    u32::from(atom)
}

/// GetClassInfoW: the class's WNDCLASSW, as the module sees it.
///
/// # Safety
///
/// The caller's WNDCLASSW to fill, as for the platform's.
#[unsafe(export_name = "f2k_export_GetClassInfoW")]
pub unsafe extern "system" fn get_class_info_w(
    instance: usize,
    name: *const u16,
    out: *mut WndClass,
) -> u32 {
    // SAFETY: the caller's structure.
    let mut out = unsafe { Out::new(out) };
    class_info(instance, name as usize, name as usize, false, &mut out)
}

/// GetClassInfoA: GetClassInfoW's, the name converted first.
///
/// # Safety
///
/// `name` is an atom or a NUL-terminated string, and the caller's WNDCLASSA to fill, as for the
/// platform's.
#[unsafe(export_name = "f2k_export_GetClassInfoA")]
pub unsafe extern "system" fn get_class_info_a(
    instance: usize,
    name: *const u8,
    out: *mut WndClass,
) -> u32 {
    // SAFETY: the caller's contract.
    let wide = unsafe { NameA::new(name) };
    // SAFETY: as above.
    let mut out = unsafe { Out::new(out) };
    wide.with_wide(|wide| class_info(instance, wide, name as usize, true, &mut out))
        .unwrap_or(0)
}

/// GetClassInfoExW: the class's WNDCLASSEXW, as the module sees it (GetClassInfoW's, with the
/// small icon: none when the window manager made it from the large one); the class's atom, by name
/// or by atom.
///
/// # Safety
///
/// The caller's WNDCLASSEXW to fill, as for the platform's.
#[unsafe(export_name = "f2k_export_GetClassInfoExW")]
pub unsafe extern "system" fn get_class_info_ex_w(
    instance: usize,
    name: *const u16,
    out: *mut WndClassEx,
) -> u32 {
    // SAFETY: the caller's structure.
    let mut out = unsafe { Out::new(out) };
    put_class_info_ex(instance, name as usize, name as usize, false, &mut out)
}

/// GetClassInfoExA: GetClassInfoExW's, the name converted first, the procedure and the menu name
/// in the narrow form.
///
/// # Safety
///
/// `name` is an atom or a NUL-terminated string, and the caller's WNDCLASSEXA to fill, as for the
/// platform's.
#[unsafe(export_name = "f2k_export_GetClassInfoExA")]
pub unsafe extern "system" fn get_class_info_ex_a(
    instance: usize,
    name: *const u8,
    out: *mut WndClassEx,
) -> u32 {
    // SAFETY: the caller's contract.
    let wide = unsafe { NameA::new(name) };
    // SAFETY: as above.
    let mut out = unsafe { Out::new(out) };
    wide.with_wide(|wide| put_class_info_ex(instance, wide, name as usize, true, &mut out))
        .unwrap_or(0)
}

// --- Class data ----------------------------------------------------------------------------------

/// GetClassLong's core, for a caller of the narrow (`ansi`) or wide form: the field of the window's
/// class at `index` (its procedure and menu name in the caller's form), or the dword of its extra
/// bytes at that offset; 0 with the last error for a failure (1400 for a handle naming no window,
/// 1413 for an index naming no field or extra bytes past the class's own).
fn get_class_long(window: usize, index: i32, ansi: bool) -> u32 {
    if index >= 0 {
        let mut value = 0u32;
        let index = rtl::window::QUERY_CLASS_EXTRA | index as u32;
        return failed_with(
            imports::query_window(window, index, &mut value),
            crate::window_error,
        )
        .map_or(0, |()| value);
    }
    let mut class = rtl::window::WindowClass::default();
    if crate::answered(imports::query_window(
        window,
        rtl::window::QUERY_WINDOW_CLASS,
        &mut class,
    ))
    .is_none()
    {
        return 0;
    }
    match index {
        GCL_MENUNAME => menu_for(class.menu_name as usize, ansi) as u32,
        GCL_HBRBACKGROUND => class.background,
        GCL_HCURSOR => class.cursor,
        GCL_HICON => class.icon,
        GCL_HMODULE => class.module,
        GCL_CBWNDEXTRA => class.cb_wnd_extra,
        GCL_CBCLSEXTRA => class.cb_cls_extra,
        GCL_WNDPROC => procedure::value_for(
            Procedure {
                address: class.wnd_proc,
                ansi: class.flags & rtl::window::CLASS_ANSI_PROC != 0,
            },
            ansi,
        ),
        GCL_STYLE => class.style,
        GCW_ATOM => class.atom,
        GCL_HICONSM => class.icon_sm,
        _ => failed(ERROR_INVALID_INDEX).unwrap_or(0),
    }
}

/// SetClassLong's core, for a caller of the narrow (`ansi`) or wide form: the field of the window's
/// class at `index` set to `value` (a procedure handle sets the procedure it names; a string menu
/// name the copies the class keeps), or the dword of its extra bytes at that offset; the value it
/// held (in the caller's form, as GetClassLong answers it), or 0 with the last error for a
/// failure. A class's procedure keeps its form: the window manager's class records the form it was
/// registered with.
///
/// # Safety
///
/// For GCL_MENUNAME, `value` is an integer or a NUL-terminated string of the caller's form.
unsafe fn set_class_long(window: usize, index: i32, value: u32, ansi: bool) -> u32 {
    let mut copies = None;
    let value = match index {
        GCL_WNDPROC => procedure::resolve(value, ansi).address,
        GCL_MENUNAME if value >> 16 != 0 => {
            let block = if ansi {
                // SAFETY: the caller's contract: a NUL-terminated narrow string.
                let name = unsafe { NameA::new(value as usize as *const u8) };
                match name {
                    NameA::Text(text) => crate::with_wide(text.bytes(), menu_copies).flatten(),
                    NameA::Id(id) => Some(usize::from(id)),
                }
            } else {
                // SAFETY: the caller's contract: a NUL-terminated wide string.
                menu_copies(unsafe { rtl::cstr::units_until_nul(value as usize as *const u16) })
            };
            let Some(block) = block else {
                return failed(crate::ERROR_NOT_ENOUGH_MEMORY).unwrap_or(0);
            };
            copies = Some(block);
            block as u32
        }
        _ => value,
    };
    let Some(previous) = failed_with(
        imports::set_class_long(window, index, value),
        crate::window_error,
    ) else {
        if let Some(block) = copies {
            imports::local_free(block);
        }
        return 0;
    };
    match index {
        GCL_WNDPROC => {
            let mut class = rtl::window::WindowClass::default();
            let _ = imports::query_window(window, rtl::window::QUERY_WINDOW_CLASS, &mut class);
            let form = class.flags & rtl::window::CLASS_ANSI_PROC != 0;
            procedure::value_for(
                Procedure {
                    address: previous,
                    ansi: form,
                },
                ansi,
            )
        }
        GCL_MENUNAME => menu_for(previous as usize, ansi) as u32,
        _ => previous,
    }
}

/// GetClassLongW: the field of the window's class at `index` (GCL_*, GCW_ATOM, or an offset into
/// its extra bytes), a narrow procedure as a handle naming it; 0 with the last error for a
/// failure.
#[unsafe(export_name = "f2k_export_GetClassLongW")]
pub extern "system" fn get_class_long_w(window: usize, index: i32) -> u32 {
    get_class_long(window, index, false)
}

/// GetClassLongA: GetClassLongW's, a wide procedure as a handle naming it, the menu name narrow.
#[unsafe(export_name = "f2k_export_GetClassLongA")]
pub extern "system" fn get_class_long_a(window: usize, index: i32) -> u32 {
    get_class_long(window, index, true)
}

/// SetClassLongW: the field of the window's class at `index` set; the value it held, or 0 with the
/// last error.
///
/// # Safety
///
/// For GCL_MENUNAME, `value` is an integer or a NUL-terminated wide string, as for the platform's.
#[unsafe(export_name = "f2k_export_SetClassLongW")]
pub unsafe extern "system" fn set_class_long_w(window: usize, index: i32, value: i32) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { set_class_long(window, index, value as u32, false) }
}

/// SetClassLongA: SetClassLongW's, a procedure given as an address taking the narrow forms, a menu
/// name narrow.
///
/// # Safety
///
/// For GCL_MENUNAME, `value` is an integer or a NUL-terminated narrow string, as for the
/// platform's.
#[unsafe(export_name = "f2k_export_SetClassLongA")]
pub unsafe extern "system" fn set_class_long_a(window: usize, index: i32, value: i32) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { set_class_long(window, index, value as u32, true) }
}

/// GetClassNameW: the name of the window's class, at most `max - 1` characters and a NUL into the
/// caller's buffer; the characters copied, or 0 with 1400 for a handle naming no window.
#[unsafe(export_name = "f2k_export_GetClassNameW")]
pub extern "system" fn get_class_name_w(window: usize, name: *mut u16, max: i32) -> i32 {
    let max = max.max(0) as u32;
    // SAFETY: the caller's buffer of `max` characters, handed to the kernel unread.
    let buffer = unsafe { UserBuffer::new(name.cast(), 2 * max) };
    crate::answered(imports::class_name(window, buffer, max)).map_or(0, |copied| copied as i32)
}

/// GetClassNameA: GetClassNameW's name converted to the ANSI code page, at most `max - 1` bytes
/// and a NUL; the bytes copied.
///
/// # Safety
///
/// The caller's buffer of `max` bytes, as for the platform's.
#[unsafe(export_name = "f2k_export_GetClassNameA")]
pub unsafe extern "system" fn get_class_name_a(window: usize, name: *mut u8, max: i32) -> i32 {
    // SAFETY: the caller's buffer.
    let buffer = unsafe { caller_bytes_mut(name, max.max(0) as usize) };
    class_name_a(window, buffer)
}

/// GetClassNameA's core, into the caller's buffer (none: one the call cannot reach).
fn class_name_a(window: usize, buffer: Option<&mut [u8]>) -> i32 {
    let mut units = [0u16; CLASS_NAME_UNITS];
    let max = units.len() as u32;
    let Some(copied) = crate::answered(imports::class_name(
        window,
        UserBuffer::from(&mut units[..]),
        max,
    )) else {
        return 0;
    };
    let Some(buffer) = buffer else {
        return failed(ERROR_NOACCESS).unwrap_or(0);
    };
    let Some(room) = buffer.len().checked_sub(1) else {
        return 0;
    };
    let written = imports::unicode_to_multi_byte(&mut buffer[..room], &units[..copied as usize]);
    buffer[written] = 0;
    written as i32
}

#[cfg(test)]
mod tests;
