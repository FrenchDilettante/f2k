//! win32k's window station and window services: the classes, the windows, their properties,
//! timers, queries and positions.

use rtl::pod::Pod;
use rtl::status::{checked, written, NtStatus};
use rtl::window::{WindowPlacement, WindowPos};

use super::{raw, UserBuffer};
use crate::class::WndClassExW;
use crate::Out;

// --- win32k

/// NtUserGetProcessWindowStation: the process's window station handle.
pub fn process_window_station() -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|handle| unsafe { raw::NtUserGetProcessWindowStation(handle) })
}

/// NtUserGetGuiResources: the count of the objects of `flags`' kind (GR_GDIOBJECTS,
/// GR_USEROBJECTS) the process `process` names holds.
pub fn gui_resources(process: usize, flags: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the count into the local.
    written(|count| unsafe { raw::NtUserGetGuiResources(process, flags, count) })
}

/// NtUserGetThreadDesktop: the desktop handle of the process's thread `thread_id`.
pub fn thread_desktop(thread_id: u32) -> Result<u32, NtStatus> {
    // SAFETY: the service writes the handle into the local.
    written(|handle| unsafe { raw::NtUserGetThreadDesktop(thread_id, handle) })
}

/// NtUserGetObjectInformation: `object`'s information `index` into `information` when it holds
/// it, the length the information takes into `needed` in every case (a null address for none:
/// the kernel refuses it).
pub fn object_information(
    object: usize,
    index: u32,
    information: UserBuffer,
    needed: Option<&mut Out<'_, u32>>,
) -> Result<(), NtStatus> {
    let needed = needed.map_or(core::ptr::null_mut(), |needed| needed.as_ptr());
    // SAFETY: the kernel probes the buffer and the length's place, and writes them through its
    // fault-tolerant copies; neither is memory this DLL holds a reference into.
    checked(unsafe {
        raw::NtUserGetObjectInformation(object, index, information.at, information.length, needed)
    })
}

// --- win32k: window classes

/// NtUserRegisterClassExWOW: the class `class` describes, named `name` (a NUL-terminated UTF-16
/// string's address, or an integer atom), registered with the flags word `flags`, `narrow` the
/// narrow form of its procedure a narrow caller's windows take (0 for none: user32's own classes
/// name one): its atom. The service answers a duplicate with STATUS_OBJECT_NAME_EXISTS, an
/// informational status, so any status but STATUS_SUCCESS is the registration's failure.
pub fn register_class(
    class: &WndClassExW,
    name: usize,
    flags: u32,
    narrow: u32,
) -> Result<u16, NtStatus> {
    let (mut atom, mut wow) = (0u32, 0u32);
    // SAFETY: the kernel reads the structure, the name and the menu name it points at (this DLL's
    // own, or the caller's, alive for the call), and writes the two locals.
    let status = unsafe {
        raw::NtUserRegisterClassExWOW(class, name, flags, narrow, &raw mut atom, &raw mut wow)
    };
    if status != rtl::status::STATUS_SUCCESS {
        return Err(NtStatus(status));
    }
    Ok(atom as u16)
}

/// NtUserUnregisterClass: the class `name` (as [`register_class`] takes it) of the module
/// `instance` unregistered.
pub fn unregister_class(name: usize, instance: usize) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the name through its fault-tolerant copies.
    checked(unsafe { raw::NtUserUnregisterClass(name, instance) })
}

/// NtUserGetClassInfo: the fields of the class `name` (as [`register_class`] takes it) the module
/// `instance` sees, into `class`; the class's atom, with rtl::window's CLASS_INFO_ANSI_PROC when
/// its procedure takes the narrow forms of the messages.
pub fn class_info(instance: usize, name: usize, class: &mut WndClassExW) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the name through its fault-tolerant copies, and reads and writes the
    // local structure and the local answer.
    written(|answer| unsafe { raw::NtUserGetClassInfo(instance, name, class, answer) })
}

/// NtUserSetClassLong: the field of `window`'s class at `index` (GCL_*, or an offset into its extra
/// bytes) set to `value` (GCL_MENUNAME's a string's address or an integer id); the value it held.
pub fn set_class_long(window: usize, index: i32, value: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads a menu name through its fault-tolerant copies, and writes the
    // local.
    written(|previous| unsafe { raw::NtUserSetClassLong(window, index, value, previous) })
}

/// NtUserGetClassName: the name of `window`'s class, at most `max` units into `name` (its
/// terminator included); the units copied, the terminator not counted.
pub fn class_name(window: usize, name: UserBuffer, max: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the buffer through its fault-tolerant copies (no memory this DLL
    // holds a reference into), and the count into the local.
    written(|copied| unsafe { raw::NtUserGetClassName(window, name.at, max, copied) })
}

// --- win32k: windows

/// What NtUserCreateWindowEx takes: CreateWindowExW's arguments, the strings as NUL-terminated
/// UTF-16 strings' addresses (the class name an atom when its high word is zero, the window name
/// zero for none), the private ANSI-creator bit in the extended style for a narrow caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Creation {
    pub ex_style: u32,
    pub class: usize,
    pub name: usize,
    pub style: u32,
    pub x: i32,
    pub y: i32,
    pub cx: i32,
    pub cy: i32,
    pub parent: usize,
    pub menu: usize,
    pub instance: usize,
    pub param: usize,
    /// The Windows version the caller expects, its major version in the high word.
    pub version: u32,
}

/// NtUserCreateWindowEx: the window `creation` describes, made: its handle. A failure carries the
/// handle the service wrote all the same: zero, or the dead handle of a window its procedure
/// destroyed inside WM_NCCREATE, which Windows 2000's CreateWindowEx answers with the error.
pub fn create_window(creation: &Creation) -> Result<u32, (NtStatus, u32)> {
    let mut window = 0u32;
    let c = creation;
    // SAFETY: the kernel reads the two strings through its fault-tolerant copies (this DLL's own,
    // or the caller's, alive for the call), and writes the handle into the local.
    let answer = checked(unsafe {
        raw::NtUserCreateWindowEx(
            c.ex_style,
            c.class,
            c.name,
            c.style,
            c.x,
            c.y,
            c.cx,
            c.cy,
            c.parent,
            c.menu,
            c.instance,
            c.param,
            c.version,
            &raw mut window,
        )
    });
    answer.map(|()| window).map_err(|status| (status, window))
}

/// NtUserDestroyWindow: `window` destroyed.
pub fn destroy_window(window: usize) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserDestroyWindow(window) })
}

/// NtUserSetWindowFNID: `window` marked as the kind of window `fnid` names (rtl::window's
/// FNID_*), for its life.
pub fn set_window_fnid(window: usize, fnid: u32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserSetWindowFNID(window, fnid) })
}

/// NtUserFindWindowEx: the first child of `parent` (0: the top-level windows) after `after` (0:
/// from the top) of the class `class` (a NUL-terminated UTF-16 string's address or an atom) titled
/// `name` (a NUL-terminated UTF-16 string's address), 0 for any of either: its handle, 0 for none.
pub fn find_window_ex(
    parent: usize,
    after: usize,
    class: usize,
    name: usize,
) -> Result<u32, NtStatus> {
    // SAFETY: the kernel reads the names through its fault-tolerant copies (the caller's, alive
    // for the call) and writes the local.
    written(|found| unsafe { raw::NtUserFindWindowEx(parent, after, class, name, found) })
}

/// NtUserSetParent: `window` reparented to `new_parent` (0 the desktop, HWND_MESSAGE the message
/// window): its old parent's handle, 0 for none.
pub fn set_parent(window: usize, new_parent: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|old| unsafe { raw::NtUserSetParent(window, new_parent, old) })
}

/// NtUserGetAncestor: one of `window`'s ancestors (a rtl::user GA_* flag): its handle, 0 for
/// none.
pub fn get_ancestor(window: usize, flags: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|ancestor| unsafe { raw::NtUserGetAncestor(window, flags, ancestor) })
}

/// NtUserSetProp: the window's property `atom` set to `data`.
pub fn set_prop(window: usize, atom: u16, data: u32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserSetProp(window, u32::from(atom), data) })
}

/// NtUserRemoveProp: the window's property `atom` taken off: its data, 0 for none.
pub fn remove_prop(window: usize, atom: u16) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|data| unsafe { raw::NtUserRemoveProp(window, u32::from(atom), data) })
}

/// NtUserBuildPropList: the window's properties, as many as `list` holds, and how many it has
/// (more than were written when they do not all fit).
pub fn build_prop_list(
    window: usize,
    list: &mut [rtl::window::PropSet],
) -> Result<usize, NtStatus> {
    let mut count = 0u32;
    // SAFETY: the kernel writes the caller's slice, as long as its length, and the local.
    let status = unsafe {
        raw::NtUserBuildPropList(window, list.as_mut_ptr(), list.len() as u32, &raw mut count)
    };
    if status == rtl::status::STATUS_BUFFER_TOO_SMALL {
        return Ok(count as usize);
    }
    checked(status)?;
    Ok(count as usize)
}

/// The WNDENUMPROC `proc` the program handed EnumWindows or EnumChildWindows, called with a
/// window: its answer (zero stops the enumeration).
pub fn call_window_enum_procedure(proc: u32, window: u32, lparam: u32) -> u32 {
    // SAFETY: `proc` is the program's own callback, handed over for this.
    unsafe { raw::call_window_enum_procedure(proc, window, lparam) }
}

/// NtUserSetTimer: the timer `id` of `window` (0: a thread timer) set to come due every `elapse`
/// milliseconds, its WM_TIMER's lParam `func` (a TimerProc, 0 for none): the timer's id.
pub fn set_timer(window: usize, id: u32, elapse: u32, func: usize) -> Result<u32, NtStatus> {
    // SAFETY: the kernel keeps the TimerProc's address as a value and writes the local.
    written(|made| unsafe { raw::NtUserSetTimer(window, id, elapse, func, made) })
}

/// NtUserKillTimer: the timer `id` of `window` gone.
pub fn kill_timer(window: usize, id: u32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserKillTimer(window, id) })
}

/// NtUserQueryWindow: what `index` (rtl::window's QUERY_ indexes) asks about `window`, into
/// `answer`, whose size is the answer's.
pub fn query_window<T: Pod>(window: usize, index: u32, answer: &mut T) -> Result<(), NtStatus> {
    let bytes = answer.as_bytes_mut();
    // SAFETY: the kernel writes the local answer, as long as its length.
    checked(unsafe {
        raw::NtUserQueryWindow(window, index, bytes.as_mut_ptr(), bytes.len() as u32)
    })
}

/// NtUserQueryWindow's QUERY_WINDOW_TEXT into `answer` (two units at least): `window`'s text's
/// length, its first two units of `answer`, and as many of its units as the rest holds after them.
pub fn query_window_text(window: usize, answer: &mut [u16]) -> Result<usize, NtStatus> {
    let length = 2 * answer.len() as u32;
    // SAFETY: the kernel writes the local answer, as long as its length.
    checked(unsafe {
        raw::NtUserQueryWindow(
            window,
            rtl::window::QUERY_WINDOW_TEXT,
            answer.as_mut_ptr().cast(),
            length,
        )
    })?;
    Ok(answer[0] as usize | (answer[1] as usize) << 16)
}

/// NtUserSetWindowPos: SetWindowPos's change.
#[allow(clippy::too_many_arguments)]
pub fn set_window_pos(
    window: usize,
    insert_after: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserSetWindowPos(window, insert_after, x, y, cx, cy, flags) })
}

/// NtUserMoveWindow: MoveWindow's change.
pub fn move_window(
    window: usize,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    repaint: bool,
) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserMoveWindow(window, x, y, cx, cy, repaint as u32) })
}

/// NtUserShowWindow: ShowWindow's change, its answer (the window's visibility before it).
pub fn show_window(window: usize, command: i32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the answer into the local.
    written(|previous| unsafe { raw::NtUserShowWindow(window, command, previous) })
}

/// NtUserShowWindowAsync: ShowWindowAsync's change.
pub fn show_window_async(window: usize, command: i32) -> Result<(), NtStatus> {
    // SAFETY: no pointers.
    checked(unsafe { raw::NtUserShowWindowAsync(window, command) })
}

/// NtUserGetWindowPlacement: `window`'s WINDOWPLACEMENT.
pub fn window_placement(window: usize) -> Result<WindowPlacement, NtStatus> {
    // SAFETY: the kernel writes the local structure.
    written(|placement| unsafe { raw::NtUserGetWindowPlacement(window, placement) })
}

/// NtUserSetWindowPlacement: `placement` made `window`'s, its show command carried out.
pub fn set_window_placement(window: usize, placement: &WindowPlacement) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the local structure.
    checked(unsafe { raw::NtUserSetWindowPlacement(window, placement) })
}

/// NtUserEndDeferWindowPosEx: a deferred batch's `positions` carried out, in order (at most the
/// window manager's DEFER_POSITIONS of them at once).
pub fn end_defer_window_pos(positions: &[WindowPos]) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the local positions.
    checked(unsafe { raw::NtUserEndDeferWindowPosEx(positions.as_ptr(), positions.len() as u32) })
}

/// NtUserSetWindowLong: SetWindowLong's change of `window`'s field at `index` (rtl::window's GWL_*,
/// or an offset into its extra bytes) to `value`, through the narrow entry point when `ansi`: the
/// value the field held, and for GWL_WNDPROC whether the procedure it held took the narrow forms
/// of the messages.
pub fn set_window_long(
    window: usize,
    index: i32,
    value: u32,
    ansi: bool,
) -> Result<(u32, bool), NtStatus> {
    let (mut previous, mut previous_ansi) = (0u32, 0u32);
    // SAFETY: the kernel writes the two locals.
    checked(unsafe {
        raw::NtUserSetWindowLong(
            window,
            index,
            value,
            ansi as u32,
            &raw mut previous,
            &raw mut previous_ansi,
        )
    })?;
    Ok((previous, previous_ansi != 0))
}

/// NtUserSetWindowWord: SetWindowWord's change of the word at `index` in `window`'s extra bytes to
/// `value`: the word it held.
pub fn set_window_word(window: usize, index: i32, value: u16) -> Result<u16, NtStatus> {
    // SAFETY: the kernel writes the local.
    written(|previous| unsafe { raw::NtUserSetWindowWord(window, index, value as u32, previous) })
        .map(|previous| previous as u16)
}

/// NtUserDefSetText: `window`'s text set to the NUL-terminated UTF-16 string at `text` (zero: the
/// empty text).
pub fn def_set_text(window: usize, text: usize) -> Result<(), NtStatus> {
    // SAFETY: the kernel reads the string through its fault-tolerant copies (this DLL's own, or the
    // caller's, alive for the call); it writes no memory.
    checked(unsafe { raw::NtUserDefSetText(window, text) })
}

/// NtUserChildWindowFromPointEx: the child of `parent` holding the point of its client area, as
/// the CWP_ flags pass over children: its handle, `parent` itself when none holds it, 0 for a point
/// outside `parent`.
pub fn child_window_from_point(parent: usize, x: i32, y: i32, flags: u32) -> Result<u32, NtStatus> {
    // SAFETY: the kernel writes the handle into the local.
    written(|child| unsafe { raw::NtUserChildWindowFromPointEx(parent, x, y, flags, child) })
}
