//! The class services (F2K's argument lists, see [`crate::win32k`]).

#[cfg(target_arch = "x86")]
use rtl::pod::Pod;
#[cfg(target_arch = "x86")]
use rtl::window::GCLP_MENUNAME;

#[cfg(target_arch = "x86")]
use super::*;
use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::status::*;

/// Read a NUL-terminated UTF-16 name from the caller at `raw` into `units` (an integer atom when
/// the raw value's high word is zero). A name longer than the buffer is refused.
#[cfg(target_arch = "x86")]
pub(in crate::win32k) fn read_name(raw: u32, units: &mut [u16]) -> Result<Name<'_>, NtStatus> {
    if raw & !0xFFFF == 0 {
        return Ok(Name::Atom(raw as u16));
    }
    let at = UserAddr(raw);
    let mut len = 0;
    loop {
        if len >= units.len() {
            return Err(STATUS_INVALID_PARAMETER);
        }
        let unit = at.offset(2 * len as u32).cast::<u16>().read()?;
        if unit == 0 {
            break;
        }
        units[len] = unit;
        len += 1;
    }
    Ok(Name::Text(&units[..len]))
}

/// The menu name argument from its raw value (WNDCLASSEXW's, or SetClassLong's for
/// GCLP_MENUNAME): none, an integer id, or a string.
#[cfg(target_arch = "x86")]
fn read_menu(raw: u32, units: &mut [u16]) -> Result<MenuArg<'_>, NtStatus> {
    if raw == 0 {
        return Ok(MenuArg::None);
    }
    if raw & !0xFFFF == 0 {
        return Ok(MenuArg::Id(raw as u16));
    }
    match read_name(raw, units)? {
        Name::Text(text) => Ok(MenuArg::Text(text)),
        Name::Atom(id) => Ok(MenuArg::Id(id)),
    }
}

/// The window a handle names, as the class-change services see it: the window registry's own
/// record, through its class view.
#[cfg(target_arch = "x86")]
fn window_of(windows: &crate::win32k::window::Windows, window: Handle) -> Option<Window> {
    windows.class_window(window.raw())
}

/// NtUserRegisterClassExWOW(WndClass, ClassName, Flags, NarrowProc, Atom, Wow): register the
/// class the caller's WNDCLASSEXW describes; its class-name atom into `atom` (the caller answers 0
/// on failure). `NarrowProc`, when not 0, is the narrow form of the class's procedure, which a
/// narrow caller's windows take ([`Registry::set_narrow_procedure`]: user32's own classes). The
/// `wow` out word is zero: F2K has no 16-bit classes.
#[cfg(target_arch = "x86")]
pub fn register_class_ex_wow(
    call: &mut NtCall,
    wc: UserAddr,
    class_name: u32,
    flags: u32,
    narrow_proc: u32,
    atom: UserPtr<u32>,
    wow: UserPtr<u32>,
) -> NtResult {
    let flags = RegisterFlags::from_user_bits(flags).map_err(Failure::status)?;
    let wc = wc.cast::<WndClassExW>().read()?;
    let mut name_units = [0u16; MAX_ATOM_NAME];
    let name = read_name(class_name, &mut name_units)?;
    let mut menu_units = [0u16; MAX_MENU_NAME];
    let menu = read_menu(wc.menu_name, &mut menu_units)?;
    let caller = crate::win32k::winsta::gui_thread(call)?;
    let registered = {
        let mut manager = crate::win32k::window::lock(call.passive());
        let manager = &mut *manager;
        let registered = manager.classes.register_class(
            &manager.windows.handles,
            &wc,
            name,
            menu,
            caller.owner,
            flags,
            caller.desktop,
        );
        if let (Ok(atom), true) = (registered, narrow_proc != 0) {
            manager
                .classes
                .set_narrow_procedure(atom, caller.owner, wc.instance, narrow_proc);
        }
        if let Ok(atom) = registered {
            manager.classes.cache_small_icon(
                &mut manager.windows.handles,
                atom,
                caller.owner,
                wc.instance,
            );
        }
        registered
    };
    // Windows 2000 takes any class-extra size its pool has room for; the record holds a fixed one.
    if registered.is_err() && wc.cb_cls_extra > MAX_CLASS_EXTRA as i32 {
        crate::dbgprint::unhandled(
            "win32k",
            "NtUserRegisterClassExWOW",
            format_args!("cbClsExtra={}", wc.cb_cls_extra),
            format_args!("more than {MAX_CLASS_EXTRA} class-extra bytes are not yet implemented"),
        );
    }
    let value = registered.map_err(Failure::status)?;
    atom.write(value as u32)?;
    wow.write(0)?;
    Ok(STATUS_SUCCESS)
}

/// NtUserUnregisterClass(ClassName, Instance): unregister the class; refused while it still has
/// windows.
#[cfg(target_arch = "x86")]
pub fn unregister_class(call: &mut NtCall, class_name: u32, instance: u32) -> NtResult {
    let mut units = [0u16; MAX_ATOM_NAME];
    let name = read_name(class_name, &mut units)?;
    let owner = crate::win32k::winsta::gui_thread(call)?.owner;
    {
        let mut manager = crate::win32k::window::lock(call.passive());
        let manager = &mut *manager;
        manager
            .classes
            .unregister_class(&mut manager.windows.handles, name, owner, instance)
            .map_err(Failure::status)?;
    }
    Ok(STATUS_SUCCESS)
}

/// NtUserGetClassInfo(Instance, ClassName, WndClass, Answer): the class's fields into the caller's
/// WNDCLASSEXW (its name fields zeroed first, so a failure copies nothing back; its menu name the
/// address its registering caller handed over, [`Registry::menu_value`]), and into `answer` the
/// class's atom in its low word, with rtl::window's CLASS_INFO_ANSI_PROC when its procedure takes
/// the narrow forms of the messages (user32 answers a caller of the other form a handle naming it).
#[cfg(target_arch = "x86")]
pub fn get_class_info(
    call: &mut NtCall,
    instance: Handle,
    class_name: u32,
    out: UserAddr,
    answer: UserPtr<u32>,
) -> NtResult {
    let out = out.cast::<WndClassExW>();
    let mut units = [0u16; MAX_ATOM_NAME];
    let name = read_name(class_name, &mut units)?;
    let owner = crate::win32k::winsta::gui_thread(call)?.owner;
    let module = (instance.raw() != 0).then_some(instance.raw());
    let mut wc = out.read()?;
    wc.menu_name = 0;
    wc.class_name = 0;
    out.write(wc)?;
    let info = crate::win32k::window::lock(call.passive())
        .classes
        .get_class_info(name, module, owner, true)
        .map_err(Failure::status)?;
    out.write(WndClassExW {
        cb_size: core::mem::size_of::<WndClassExW>() as u32,
        style: info.style,
        wnd_proc: info.wnd_proc,
        cb_cls_extra: info.cb_cls_extra,
        cb_wnd_extra: info.cb_wnd_extra,
        instance: info.instance,
        icon: info.icon,
        cursor: info.cursor,
        background: info.background,
        menu_name: info.menu_value,
        class_name: 0,
        icon_sm: info.icon_sm,
    })?;
    let form = if info.ansi_proc {
        rtl::window::CLASS_INFO_ANSI_PROC
    } else {
        0
    };
    answer.write(u32::from(info.atom) | form)?;
    Ok(STATUS_SUCCESS)
}

/// NtUserGetClassName(Window, ClassName, MaxCount, Copied): the name of the window's class
/// (GetClassNameW's), any process's window: at most `max_count` units into the caller's buffer,
/// its terminator included, the name cut to `max_count - 1` units when it does not fit; the units
/// copied, the terminator not counted, into `copied`. A `max_count` of 0 copies nothing.
#[cfg(target_arch = "x86")]
pub fn get_class_name(
    call: &mut NtCall,
    window: Handle,
    buffer: UserAddr,
    max_count: u32,
    copied: UserPtr<u32>,
) -> NtResult {
    // A class name is an atom's name or '#' and five digits: MAX_ATOM_NAME units at most.
    let mut units = [0u16; MAX_ATOM_NAME + 1];
    let length = {
        let manager = crate::win32k::window::lock(call.passive());
        let window = window_of(&manager.windows, window)
            .ok_or(crate::win32k::window::Failure::InvalidWindowHandle.status())?;
        manager.classes.class_name(window.class, &mut units)
    };
    let count = length.min((max_count as usize).saturating_sub(1));
    if max_count != 0 {
        units[count] = 0;
        buffer.write(&units.as_bytes()[..2 * (count + 1)])?;
    }
    copied.write(count as u32)?;
    Ok(STATUS_SUCCESS)
}

/// NtUserSetClassLong(Window, Index, Value, Previous): the class-data change; the old value into
/// `previous`. For GCLP_MENUNAME the value is the new menu name, a string pointer or an integer
/// id; an icon change notifies the class's windows.
#[cfg(target_arch = "x86")]
pub fn set_class_long(
    call: &mut NtCall,
    window: Handle,
    index: i32,
    value: u32,
    previous: UserPtr<u32>,
) -> NtResult {
    let mut units = [0u16; MAX_MENU_NAME];
    let menu = if index == GCLP_MENUNAME {
        read_menu(value, &mut units)?
    } else {
        MenuArg::None
    };
    let caller = crate::win32k::winsta::gui_thread(call)?.owner;
    let old = {
        let mut manager = crate::win32k::window::lock(call.passive());
        let crate::win32k::window::WindowManager {
            windows, classes, ..
        } = &mut *manager;
        let target = window_of(windows, window)
            .ok_or(crate::win32k::window::Failure::InvalidWindowHandle.status())?;
        let view = windows.class_view(window.raw());
        let (handles, mut views) = windows.handles_and_class_views();
        // The notice has nothing to change yet: the window records cache no small icon and draw
        // no caption until the painting lands.
        classes
            .set_class_long(
                handles,
                &target,
                caller,
                index,
                value,
                menu,
                view.as_ref(),
                &mut views,
                &mut |_, _| {},
            )
            .map_err(Failure::status)?
    };
    previous.write(old)?;
    Ok(STATUS_SUCCESS)
}

/// NtUserSetClassWord(Window, Index, Value, Previous): the word class-data change.
#[cfg(target_arch = "x86")]
pub fn set_class_word(
    call: &mut NtCall,
    window: Handle,
    index: i32,
    value: u32,
    previous: UserPtr<u32>,
) -> NtResult {
    let caller = crate::win32k::winsta::gui_thread(call)?.owner;
    let old = {
        let mut manager = crate::win32k::window::lock(call.passive());
        let crate::win32k::window::WindowManager {
            windows, classes, ..
        } = &mut *manager;
        let target = window_of(windows, window)
            .ok_or(crate::win32k::window::Failure::InvalidWindowHandle.status())?;
        classes
            .set_class_word(&target, caller, index, value as u16)
            .map_err(Failure::status)?
    };
    previous.write(old as u32)?;
    Ok(STATUS_SUCCESS)
}

// The host builds have no processes and no user memory: the services answer nothing (the host
// tests drive the registry itself).

#[cfg(not(target_arch = "x86"))]
pub fn register_class_ex_wow(
    _: &mut NtCall,
    _: UserAddr,
    _: u32,
    _: u32,
    _: u32,
    _: UserPtr<u32>,
    _: UserPtr<u32>,
) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
pub fn unregister_class(_: &mut NtCall, _: u32, _: u32) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
pub fn get_class_info(_: &mut NtCall, _: Handle, _: u32, _: UserAddr, _: UserPtr<u32>) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
pub fn get_class_name(_: &mut NtCall, _: Handle, _: UserAddr, _: u32, _: UserPtr<u32>) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
pub fn set_class_long(_: &mut NtCall, _: Handle, _: i32, _: u32, _: UserPtr<u32>) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}

#[cfg(not(target_arch = "x86"))]
pub fn set_class_word(_: &mut NtCall, _: Handle, _: i32, _: u32, _: UserPtr<u32>) -> NtResult {
    Err(STATUS_NOT_IMPLEMENTED)
}
