//! Creation, the desktop window, the queries, geometry, coordinates and hit tests: the first part
//! of [`crate::window`].

use core::sync::atomic::{AtomicU32, Ordering};

use rtl::gdi::Rect;
use rtl::status::NtStatus;
use rtl::user::{Point, WM_NCHITTEST, WS_CHILD, WS_DISABLED, WS_VISIBLE};
use rtl::window::*;
use rtl::winerror::ERROR_CANNOT_FIND_WND_CLASS;

use super::*;
use crate::imports::{self, Creation};
use crate::{
    answered,
    failed,
    failed_with,
    message,
    window_error,
    NameA,
    Out,
    ERROR_INVALID_PARAMETER,
};

/// The private extended-style bit a narrow caller's creation carries (the window remembers it was
/// made through the ANSI entry point; the kernel takes it out of the stored style).
pub const ANSI_CREATOR: u32 = 0x8000_0000;

/// The Windows version a window's creator expects: 4.0, the subsystem version MSVC 6 links its
/// programs for.
pub const EXPECTED_VERSION: u32 = 0x0004_0000;

/// How many of the window table's first handles GetDesktopWindow looks at: the boot makes the
/// desktop's windows before any other.
const BOOT_HANDLES: u32 = 16;

/// CreateWindowEx's core: the window made (user32's own classes registered in the process first),
/// the messages its creation sent received; its handle, or NULL with the creation's error. The
/// dialog manager creates its dialogs and their controls through it.
pub fn create(creation: &Creation) -> usize {
    create_or_missing(creation).unwrap_or(0)
}

/// [`create`]'s window; or, for a creation that failed, the system class Windows 2000 has and F2K
/// does not register yet when the creation named one (its name and what it is, as
/// [`crate::class::missing_system_class`] gives them), the last error set as [`create`] sets it.
pub fn create_or_missing(
    creation: &Creation,
) -> Result<usize, Option<(&'static str, &'static str)>> {
    crate::class::register_system_classes();
    let answer = imports::create_window(creation);
    let mut missing = None;
    // The kernel's own error (a child without a parent's 1406, the out-of-memory paths'
    // ERROR_OUTOFMEMORY), the class decision's 1407 telling of a system class F2K lacks.
    let error = |status: NtStatus| {
        if status == NtStatus::from_win32(ERROR_CANNOT_FIND_WND_CLASS) {
            // SAFETY: the class's name (or atom), which the service has read.
            missing = unsafe { crate::class::missing_system_class(creation.class) };
        }
        window_error(status)
    };
    // A window its procedure destroyed inside WM_NCCREATE: its dead handle, the error set.
    let answer = answer.or_else(|(status, window)| match window {
        0 => Err(status),
        window => {
            imports::set_last_error(window_error(status));
            Ok(window)
        }
    });
    match failed_with(answer, error) {
        Some(window) => Ok(window as usize),
        None => Err(missing),
    }
}

/// A CreateWindowEx call's line for a creation that failed for want of the system class
/// `missing`: `args` the call's own (its class name read as its form's string).
///
/// # Safety
///
/// `args` are the caller's arguments, as `entry`'s kinds read them.
unsafe fn log_missing(entry: &rtl::stub::Entry, missing: &str, args: &[u64; 12]) {
    // SAFETY: the caller's contract.
    unsafe {
        crate::stub::unhandled(
            entry,
            format_args!("{missing} is not yet implemented"),
            args,
        )
    };
}

/// CreateWindowEx's arguments as its line shows them.
#[allow(clippy::too_many_arguments)]
fn creation_args(
    ex_style: u32,
    class: usize,
    name: usize,
    style: u32,
    (x, y, cx, cy): (i32, i32, i32, i32),
    parent: usize,
    menu: usize,
    instance: usize,
    param: usize,
) -> [u64; 12] {
    [
        u64::from(ex_style),
        class as u64,
        name as u64,
        u64::from(style),
        x as u32 as u64,
        y as u32 as u64,
        cx as u32 as u64,
        cy as u32 as u64,
        parent as u64,
        menu as u64,
        instance as u64,
        param as u64,
    ]
}

/// CreateWindowExW: the window, its class named by a string or an atom; NULL with the last error
/// (1407 for a class there is none of).
#[unsafe(export_name = "f2k_export_CreateWindowExW")]
#[allow(clippy::too_many_arguments)]
pub extern "system" fn create_window_ex_w(
    ex_style: u32,
    class: *const u16,
    name: *const u16,
    style: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    parent: usize,
    menu: usize,
    instance: usize,
    param: usize,
) -> usize {
    let created = create_or_missing(&Creation {
        ex_style: ex_style & !ANSI_CREATOR,
        class: class as usize,
        name: name as usize,
        style,
        x,
        y,
        cx,
        cy,
        parent,
        menu,
        instance,
        param,
        version: EXPECTED_VERSION,
    });
    match created {
        Ok(window) => window,
        Err(missing) => {
            if let Some((_, missing)) = missing {
                let args = creation_args(
                    ex_style,
                    class as usize,
                    name as usize,
                    style,
                    (x, y, cx, cy),
                    parent,
                    menu,
                    instance,
                    param,
                );
                // SAFETY: the caller's arguments, its strings the ones the service read.
                unsafe { log_missing(&crate::spec::CreateWindowExW, missing, &args) };
            }
            0
        }
    }
}

/// CreateWindowExA: CreateWindowExW's window, the class name and the window name converted first,
/// the window marked as a narrow caller's.
///
/// # Safety
///
/// `class` is an atom or a NUL-terminated string, `name` a NUL-terminated string or null, as for
/// the platform's.
#[unsafe(export_name = "f2k_export_CreateWindowExA")]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "system" fn create_window_ex_a(
    ex_style: u32,
    class: *const u8,
    name: *const u8,
    style: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    parent: usize,
    menu: usize,
    instance: usize,
    param: usize,
) -> usize {
    let (class_arg, name_arg) = (class as usize, name as usize);
    // SAFETY: the caller's contract.
    let class = unsafe { NameA::new(class) };
    // SAFETY: as above.
    let name = unsafe { rtl::edge::InStr::optional(name) };
    let mut creation = Creation {
        ex_style: ex_style | ANSI_CREATOR,
        style,
        x,
        y,
        cx,
        cy,
        parent,
        menu,
        instance,
        param,
        version: EXPECTED_VERSION,
        ..Creation::default()
    };
    let created = class
        .with_wide(|class| {
            creation.class = class;
            match name {
                None => Some(create_or_missing(&creation)),
                Some(name) => crate::with_wide_z(name.bytes(), |units| {
                    creation.name = units.as_ptr() as usize;
                    create_or_missing(&creation)
                }),
            }
        })
        .flatten();
    match created {
        Some(Ok(window)) => window,
        Some(Err(Some((_, missing)))) => {
            let args = creation_args(
                ex_style & !ANSI_CREATOR,
                class_arg,
                name_arg,
                style,
                (x, y, cx, cy),
                parent,
                menu,
                instance,
                param,
            );
            // SAFETY: the caller's arguments, its strings the ones the conversion read.
            unsafe { log_missing(&crate::spec::CreateWindowExA, missing, &args) };
            0
        }
        _ => 0,
    }
}

/// DestroyWindow: the window destroyed, the messages its destruction sent received; TRUE, or FALSE
/// with the last error (1400 for a handle naming no window).
#[unsafe(export_name = "f2k_export_DestroyWindow")]
pub extern "system" fn destroy_window(window: usize) -> u32 {
    let answer = imports::destroy_window(window);
    answered(answer).is_some() as u32
}

/// The cached desktop window: found once per process.
static DESKTOP_WINDOW: AtomicU32 = AtomicU32::new(0);

/// GetDesktopWindow: the desktop window, the parent of every top-level window. No service names
/// it, so it is the window of the documented desktop class among the first handles of the window
/// table, which the boot makes before any other (found once, then kept); NULL when there is none.
#[unsafe(export_name = "f2k_export_GetDesktopWindow")]
pub extern "system" fn get_desktop_window() -> usize {
    let known = DESKTOP_WINDOW.load(Ordering::Relaxed);
    if known != 0 {
        return known as usize;
    }
    let found = (1..=BOOT_HANDLES).map(|index| index << 2).find(|&handle| {
        window_info(handle as usize).is_ok_and(|info| info.atom_window_type == DESKTOP_CLASS_ATOM)
    });
    let Some(found) = found else {
        return 0;
    };
    // The table's index alone names the window, but the handle the window manager hands out (a
    // top-level window's parent, GetParent of a child of the desktop) carries its uniqueness in
    // the high word too: the desktop's full handle is its first child's parent, kept once known.
    let full = links(found as usize)
        .ok()
        .map(|own| own.child)
        .filter(|&child| child != 0)
        .and_then(|child| links(child as usize).ok())
        .map(|child| child.parent)
        .filter(|&parent| parent != 0);
    match full {
        Some(full) => {
            DESKTOP_WINDOW.store(full, Ordering::Relaxed);
            full as usize
        }
        None => found as usize,
    }
}

/// The window's WINDOWINFO.
pub fn window_info(window: usize) -> Result<WindowInfo, NtStatus> {
    let mut info = WindowInfo {
        size: core::mem::size_of::<WindowInfo>() as u32,
        ..WindowInfo::default()
    };
    imports::query_window(window, QUERY_WINDOW_INFO, &mut info)?;
    Ok(info)
}

/// The window's client area in its own coordinates (its origin (0, 0)); none for a handle naming
/// no window (the last error untouched).
pub fn client_rect(window: usize) -> Option<Rect> {
    let info = window_info(window).ok()?;
    Some(Rect {
        left: 0,
        top: 0,
        right: info.client.right - info.client.left,
        bottom: info.client.bottom - info.client.top,
    })
}

/// The window's style; none for a handle naming no window (the last error untouched).
pub fn style_of(window: usize) -> Option<u32> {
    window_info(window).ok().map(|info| info.style)
}

/// The fields of the window's class GetClassLong reads; none for a handle naming no window (the
/// last error untouched).
pub fn class_data(window: usize) -> Option<WindowClass> {
    let mut class = WindowClass::default();
    imports::query_window(window, QUERY_WINDOW_CLASS, &mut class).ok()?;
    Some(class)
}

/// The window's relatives (its parent, owner, first child, next and previous siblings).
pub fn links(window: usize) -> Result<WindowLinks, NtStatus> {
    let mut links = WindowLinks::default();
    imports::query_window(window, QUERY_WINDOW_LINKS, &mut links)?;
    Ok(links)
}

/// The window's children, from the top of their z-order, as GetWindow(GW_CHILD) and
/// GetWindow(GW_HWNDNEXT) walk them; none past a handle naming no window.
pub fn children(window: usize) -> impl Iterator<Item = usize> {
    let first = links(window).map_or(0, |links| links.child);
    core::iter::successors((first != 0).then_some(first as usize), |&child| {
        links(child)
            .ok()
            .and_then(|links| (links.next != 0).then_some(links.next as usize))
    })
}

/// The window's visibility: whether it and every window above it have WS_VISIBLE.
fn visible(window: usize) -> Result<bool, NtStatus> {
    let mut visible = 0u32;
    imports::query_window(window, QUERY_WINDOW_VISIBLE, &mut visible)?;
    Ok(visible != 0)
}

/// Whether `window` names a window (the last error untouched either way).
pub fn is_window_alive(window: usize) -> bool {
    visible(window).is_ok()
}

/// IsWindow: whether the handle names a window; the last error untouched (as the guiwin capture
/// shows for a destroyed one).
#[unsafe(export_name = "f2k_export_IsWindow")]
pub extern "system" fn is_window(window: usize) -> u32 {
    is_window_alive(window) as u32
}

/// IsWindowVisible: whether the window and every window above it have WS_VISIBLE; FALSE with 1400
/// for a handle naming no window.
#[unsafe(export_name = "f2k_export_IsWindowVisible")]
pub extern "system" fn is_window_visible(window: usize) -> u32 {
    answered(visible(window)).unwrap_or(false) as u32
}

/// GetWindowRect: the window's rectangle in screen coordinates; FALSE with 1400 for a handle
/// naming no window (the caller's RECT untouched).
///
/// # Safety
///
/// The caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_GetWindowRect")]
pub unsafe extern "system" fn get_window_rect(window: usize, rect: *mut Rect) -> u32 {
    // SAFETY: the caller's RECT.
    let mut rect = unsafe { Out::new(rect) };
    match answered(window_info(window)) {
        Some(info) => {
            rect.set(info.window);
            1
        }
        None => 0,
    }
}

// --- The coordinates
// -------------------------------------------------------------------------------------

/// GetClientRect: the window's client area in its own coordinates, its origin (0, 0); FALSE with
/// 1400 for a handle naming no window (the caller's RECT untouched).
///
/// # Safety
///
/// The caller's RECT, as for the platform's.
#[unsafe(export_name = "f2k_export_GetClientRect")]
pub unsafe extern "system" fn get_client_rect(window: usize, rect: *mut Rect) -> u32 {
    // SAFETY: the caller's RECT.
    let mut rect = unsafe { Out::new(rect) };
    match answered(window_info(window)) {
        Some(info) => {
            rect.set(Rect {
                left: 0,
                top: 0,
                right: info.client.right - info.client.left,
                bottom: info.client.bottom - info.client.top,
            });
            1
        }
        None => 0,
    }
}

/// The screen coordinates of `window`'s client area's origin: the screen's own, (0, 0), for NULL.
fn client_origin(window: usize) -> Result<Point, NtStatus> {
    if window == 0 {
        return Ok(Point { x: 0, y: 0 });
    }
    let info = window_info(window)?;
    Ok(Point {
        x: info.client.left,
        y: info.client.top,
    })
}

/// Move the caller's point by the client origin of `window`, added (ClientToScreen, `sign` 1) or
/// taken away (ScreenToClient, `sign` -1); FALSE with 1400 for a window there is none of, NULL
/// included (the point untouched).
fn shift_point(window: usize, point: &mut Out<'_, Point>, sign: i32) -> u32 {
    if window == 0 {
        imports::set_last_error(crate::ERROR_INVALID_WINDOW_HANDLE);
        return 0;
    }
    let Some(origin) = answered(client_origin(window)) else {
        return 0;
    };
    let p = point.get();
    point.set(Point {
        x: p.x + sign * origin.x,
        y: p.y + sign * origin.y,
    });
    1
}

/// ClientToScreen: the point in the window's client coordinates moved into screen coordinates.
///
/// # Safety
///
/// The caller's POINT, as for the platform's.
#[unsafe(export_name = "f2k_export_ClientToScreen")]
pub unsafe extern "system" fn client_to_screen(window: usize, point: *mut Point) -> u32 {
    // SAFETY: the caller's POINT.
    let mut point = unsafe { Out::new(point) };
    shift_point(window, &mut point, 1)
}

/// ScreenToClient: the point in screen coordinates moved into the window's client coordinates.
///
/// # Safety
///
/// The caller's POINT, as for the platform's.
#[unsafe(export_name = "f2k_export_ScreenToClient")]
pub unsafe extern "system" fn screen_to_client(window: usize, point: *mut Point) -> u32 {
    // SAFETY: the caller's POINT.
    let mut point = unsafe { Out::new(point) };
    shift_point(window, &mut point, -1)
}

/// MapWindowPoints: the caller's `count` points moved from `from`'s client coordinates to `to`'s
/// (NULL for either: the screen's). The answer is the move, its horizontal half in the low word
/// and its vertical half in the high word, as signed 16-bit numbers; 0 with 1400 for a window
/// there is none of (the points untouched).
///
/// # Safety
///
/// `points` is the caller's array of `count` POINTs, as for the platform's.
#[unsafe(export_name = "f2k_export_MapWindowPoints")]
pub unsafe extern "system" fn map_window_points(
    from: usize,
    to: usize,
    points: *mut Point,
    count: u32,
) -> u32 {
    let (Some(source), Some(target)) = (answered(client_origin(from)), answered(client_origin(to)))
    else {
        return 0;
    };
    let (dx, dy) = (source.x - target.x, source.y - target.y);
    for index in 0..count as usize {
        // SAFETY: one of the caller's `count` POINTs, each reached once.
        let mut point = unsafe { Out::new(points.wrapping_add(index)) };
        let p = point.get();
        point.set(Point {
            x: p.x + dx,
            y: p.y + dy,
        });
    }
    (dy as u16 as u32) << 16 | dx as u16 as u32
}

/// ChildWindowFromPointEx: the child of `parent` whose rectangle holds the point (in `parent`'s
/// client coordinates), the CWP_ flags passing over the hidden, the disabled or the transparent
/// ones; `parent` itself when no child holds it; NULL for a point outside `parent`, or with 1400
/// for a handle naming no window. Only `parent`'s own children are searched (Windows 2000:
/// NtUserChildWindowFromPointEx).
#[unsafe(export_name = "f2k_export_ChildWindowFromPointEx")]
pub extern "system" fn child_window_from_point_ex(
    parent: usize,
    x: i32,
    y: i32,
    flags: u32,
) -> usize {
    answered(imports::child_window_from_point(parent, x, y, flags)).unwrap_or(0) as usize
}

/// ChildWindowFromPoint: ChildWindowFromPointEx with CWP_ALL, hidden and disabled children found
/// as any other.
#[unsafe(export_name = "f2k_export_ChildWindowFromPoint")]
pub extern "system" fn child_window_from_point(parent: usize, x: i32, y: i32) -> usize {
    child_window_from_point_ex(parent, x, y, 0)
}

/// WM_NCHITTEST's answer for a window that lets the point through to the windows under it.
const HTTRANSPARENT: i32 = -1;

/// WindowFromPoint: the window at the screen point (`x`, `y`): among the desktop's top-level
/// windows, in z-order, the first visible and enabled one whose rectangle holds it, then down its
/// children the same way while the point is in the client area, the deepest found. A window of
/// the calling process whose WM_NCHITTEST answers HTTRANSPARENT (a Static without SS_NOTIFY) is
/// passed over for the windows under it: controls `edges` and `centred` find a plain static's
/// parent and an SS_NOTIFY static itself. NULL for a point no window holds.
///
/// Windows 2000 asks only the calling thread's windows; F2K's query tells processes, not threads,
/// apart, so a window of another thread of the process is asked too (and the call waits for it).
#[unsafe(export_name = "f2k_export_WindowFromPoint")]
pub extern "system" fn window_from_point(x: i32, y: i32) -> usize {
    let desktop = get_desktop_window();
    if desktop == 0 {
        return 0;
    }
    window_under(desktop, x, y).unwrap_or(0)
}

/// The deepest window under `parent` holding the screen point, [`window_from_point`]'s search.
fn window_under(parent: usize, x: i32, y: i32) -> Option<usize> {
    let mut child = links(parent).ok()?.child as usize;
    while child != 0 {
        if let Ok(info) = window_info(child) {
            let shown = info.style & WS_VISIBLE != 0 && info.style & WS_DISABLED == 0;
            if shown && info.window.contains(x, y) && !lets_through(child, x, y) {
                if info.client.contains(x, y) {
                    if let Some(inner) = window_under(child, x, y) {
                        return Some(inner);
                    }
                }
                return Some(child);
            }
        }
        child = links(child).map_or(0, |l| l.next as usize);
    }
    None
}

/// Whether `window`, one of the calling process's, answers HTTRANSPARENT to WM_NCHITTEST at the
/// screen point.
fn lets_through(window: usize, x: i32, y: i32) -> bool {
    let ours = window_data(window).is_ok_and(|data| data.flags & WINDOW_OTHER_PROCESS == 0);
    if !ours {
        return false;
    }
    let at = ((y as u16 as u32) << 16) | x as u16 as u32;
    message::send(window, WM_NCHITTEST, 0, at as i32) == Some(HTTRANSPARENT)
}

/// The window's parent (QUERY_WINDOW_PARENT): the desktop window for a top-level window, 0 for
/// none.
fn parent_of(window: usize) -> Result<usize, NtStatus> {
    let mut parent = 0u32;
    imports::query_window(window, QUERY_WINDOW_PARENT, &mut parent)?;
    Ok(parent as usize)
}

/// IsChild: whether `window` is a child or a later descendant of `parent`, up its chain of
/// parents for as long as each window on it is a child window (WS_CHILD); a window is not its own
/// child. FALSE with 1400 when either handle names no window.
#[unsafe(export_name = "f2k_export_IsChild")]
pub extern "system" fn is_child(parent: usize, window: usize) -> u32 {
    if answered(window_info(parent)).is_none() {
        return 0;
    }
    let Some(mut info) = answered(window_info(window)) else {
        return 0;
    };
    let mut current = window;
    while info.style & WS_CHILD != 0 {
        let Some(above) = answered(parent_of(current)) else {
            return 0;
        };
        if above == 0 {
            break;
        }
        if above == parent {
            return 1;
        }
        let Some(next) = answered(window_info(above)) else {
            return 0;
        };
        (current, info) = (above, next);
    }
    0
}

/// GetWindow's commands (winuser.h's GW_*).
pub const GW_HWNDFIRST: u32 = 0;
pub const GW_HWNDLAST: u32 = 1;
pub const GW_HWNDNEXT: u32 = 2;
pub const GW_HWNDPREV: u32 = 3;
pub const GW_OWNER: u32 = 4;
pub const GW_CHILD: u32 = 5;

/// GetWindow: the window related to `window` as `command` asks: the first or the last of its
/// siblings in the z-order (GW_HWNDFIRST, GW_HWNDLAST), the sibling after or before it
/// (GW_HWNDNEXT, GW_HWNDPREV), its owner (GW_OWNER), its first child (GW_CHILD); NULL for none (the
/// last error untouched), or with 1400 for a handle naming no window, ERROR_INVALID_PARAMETER for a
/// command there is none of. Windows 2000's reads the window manager's records mapped into the
/// process; F2K's asks the kernel (NtUserQueryWindow).
#[unsafe(export_name = "f2k_export_GetWindow")]
pub extern "system" fn get_window(window: usize, command: u32) -> usize {
    let Some(own) = answered(links(window)) else {
        return 0;
    };
    let found = match command {
        GW_HWNDNEXT => own.next,
        GW_HWNDPREV => own.previous,
        GW_OWNER => own.owner,
        GW_CHILD => own.child,
        GW_HWNDFIRST => links(own.parent as usize).map_or(0, |parent| parent.child),
        GW_HWNDLAST => {
            let mut last = window as u32;
            while let Ok(next) = links(last as usize) {
                if next.next == 0 {
                    break;
                }
                last = next.next;
            }
            last
        }
        _ => return failed(ERROR_INVALID_PARAMETER).unwrap_or(0),
    };
    found as usize
}

/// FindWindowW: the first top-level window, in the z-order, of the class `class` (a string or an
/// atom; NULL: any class) titled `title` (NULL: any title; compared without regard to case); NULL
/// when there is none, with the last error for a refusal (2 for a class name that names no class).
#[unsafe(export_name = "f2k_export_FindWindowW")]
pub extern "system" fn find_window_w(class: *const u16, title: *const u16) -> usize {
    let found = imports::find_window_ex(0, 0, class as usize, title as usize);
    answered(found).unwrap_or(0) as usize
}

/// FindWindowA: FindWindowW's, the class name and the title converted first.
///
/// # Safety
///
/// `class` is an atom, a NUL-terminated string or null, `title` a NUL-terminated string or null,
/// as for the platform's.
#[unsafe(export_name = "f2k_export_FindWindowA")]
pub unsafe extern "system" fn find_window_a(class: *const u8, title: *const u8) -> usize {
    // SAFETY: the caller's contract.
    let class = unsafe { NameA::new(class) };
    // SAFETY: as above.
    let title = unsafe { rtl::edge::InStr::optional(title) };
    let find = |class: usize, title: usize| find_window_w(class as _, title as _);
    class
        .with_wide(|class| match title {
            None => Some(find(class, 0)),
            Some(title) => {
                crate::with_wide_z(title.bytes(), |units| find(class, units.as_ptr() as usize))
            }
        })
        .flatten()
        .unwrap_or(0)
}

/// FindWindowExW: the first child of `parent` (NULL: the top-level windows, the message window's
/// tree searched too when theirs held no match and no `after` window was given; HWND_MESSAGE:
/// the message window) after `after` (NULL: from the top) of the class `class` (a string or an
/// atom; NULL: any class) titled `title` (NULL: any title; compared without regard to case); NULL
/// when there is none, with the last error for a refusal (1400 for a handle naming no window, 2
/// for a class name that names no class).
#[unsafe(export_name = "f2k_export_FindWindowExW")]
pub extern "system" fn find_window_ex_w(
    parent: usize,
    after: usize,
    class: *const u16,
    title: *const u16,
) -> usize {
    let found = imports::find_window_ex(parent, after, class as usize, title as usize);
    answered(found).unwrap_or(0) as usize
}

/// FindWindowExA: FindWindowExW's, the class name and the title converted first.
///
/// # Safety
///
/// `class` is an atom, a NUL-terminated string or null, `title` a NUL-terminated string or null,
/// as for the platform's.
#[unsafe(export_name = "f2k_export_FindWindowExA")]
pub unsafe extern "system" fn find_window_ex_a(
    parent: usize,
    after: usize,
    class: *const u8,
    title: *const u8,
) -> usize {
    // SAFETY: the caller's contract.
    let class = unsafe { NameA::new(class) };
    // SAFETY: as above.
    let title = unsafe { rtl::edge::InStr::optional(title) };
    let find = |class: usize, title: usize| find_window_ex_w(parent, after, class as _, title as _);
    class
        .with_wide(|class| match title {
            None => Some(find(class, 0)),
            Some(title) => {
                crate::with_wide_z(title.bytes(), |units| find(class, units.as_ptr() as usize))
            }
        })
        .flatten()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use rtl::user::{WS_CHILD, WS_OVERLAPPED, WS_POPUP};

    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::imports::host::{procedure, wm, DESKTOP_WINDOW, HWND_MESSAGE, LAST_ERROR};

    const UNSET: u32 = 0xF2F2_F2F2;

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn arm() {
        LAST_ERROR.with(|error| error.set(UNSET));
    }

    /// A class "F2KFindWin" of a no-op procedure; its atom.
    fn register() -> u16 {
        fn recorder(_: u32, _: u32, _: u32, _: i32) -> i32 {
            0
        }
        let class = WndClass {
            wnd_proc: procedure(recorder) as usize,
            instance: 0x40_0000,
            class_name: c"F2KFindWin".as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the tests' own.
        let atom = unsafe { register_class_a(&class) };
        assert_ne!(atom, 0);
        atom
    }

    /// A window of the class, `style`, child of `parent`, titled `title`: the stand-ins keep the
    /// creation's name out of the window's text, so the text is set as the kernel would have.
    fn make(style: u32, parent: usize, title: &str) -> usize {
        let class: Vec<u16> = "F2KFindWin\0".encode_utf16().collect();
        let name: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let window = create_window_ex_w(
            0,
            class.as_ptr(),
            name.as_ptr(),
            style,
            0,
            0,
            60,
            40,
            parent,
            0,
            0,
            0,
        );
        assert_ne!(window, 0);
        wm(|wm| {
            let w = wm
                .windows
                .iter_mut()
                .find(|w| w.alive && w.handle as usize == window)
                .unwrap();
            w.text = title.encode_utf16().collect();
        });
        window
    }

    /// A NUL-terminated wide string, as a find call takes it.
    fn wide_z(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// FindWindowExW over the stand-ins' tree: every child in turn, by title, past the last, by
    /// a class atom, the top-level and message-window searches, and the refusals with their
    /// errors (1400 for a handle naming no window, 2 for a class name naming no class, the last
    /// error left as it was when nothing matches).
    ///
    /// Pins: user32.FindWindowExW
    #[test]
    fn the_find_ex_walks_the_tree_and_sets_its_errors() {
        let atom = register();
        let p = make(WS_OVERLAPPED, 0, "P1");
        let a = make(WS_CHILD, p, "one");
        let b = make(WS_CHILD, p, "two");
        let c = make(WS_CHILD, p, "one");
        let t = make(WS_POPUP, 0, "top");
        let m = make(0, HWND_MESSAGE as usize, "msg");
        let class = wide_z("F2KFindWin");
        let cls = class.as_ptr();
        let null = core::ptr::null();

        // Every child in turn, then past the last: the last error left as it was.
        arm();
        assert_eq!(find_window_ex_w(p, 0, cls, null), a);
        assert_eq!(last_error(), UNSET);
        assert_eq!(find_window_ex_w(p, a, cls, null), b);
        assert_eq!(find_window_ex_w(p, b, cls, null), c);
        arm();
        assert_eq!(find_window_ex_w(p, c, cls, null), 0);
        assert_eq!(last_error(), UNSET);
        // Top-level windows walk newest first, as the kernel links them at the head (p was made
        // before t).
        assert_eq!(find_window_ex_w(0, 0, cls, null), t);
        // By title, compared without regard to case; the empty title matches nothing here.
        let one = wide_z("ONE");
        assert_eq!(find_window_ex_w(p, 0, cls, one.as_ptr()), a);
        assert_eq!(find_window_ex_w(p, a, cls, one.as_ptr()), c);
        arm();
        assert_eq!(find_window_ex_w(p, c, cls, one.as_ptr()), 0);
        assert_eq!(last_error(), UNSET);
        let two = wide_z("two");
        assert_eq!(find_window_ex_w(p, 0, null, two.as_ptr()), b);
        let empty = wide_z("");
        arm();
        assert_eq!(find_window_ex_w(p, 0, null, empty.as_ptr()), 0);
        assert_eq!(last_error(), UNSET);
        // A class atom passes through; a class name naming no class is refused with 2.
        assert_eq!(
            find_window_ex_w(p, 0, atom as usize as *const u16, two.as_ptr()),
            b
        );
        let missing = wide_z("NoSuchClass");
        arm();
        assert_eq!(find_window_ex_w(p, 0, missing.as_ptr(), null), 0);
        assert_eq!(last_error(), 2);
        // The top-level search: the desktop's tree first, the message window's tree too when
        // theirs held no match; the desktop's own handle searches only the desktop's tree.
        let top = wide_z("top");
        assert_eq!(find_window_ex_w(0, 0, cls, top.as_ptr()), t);
        let msg = wide_z("msg");
        assert_eq!(find_window_ex_w(0, 0, cls, msg.as_ptr()), m);
        assert_eq!(find_window_ex_w(HWND_MESSAGE as usize, 0, cls, null), m);
        arm();
        assert_eq!(
            find_window_ex_w(DESKTOP_WINDOW as usize, 0, cls, msg.as_ptr()),
            0
        );
        assert_eq!(last_error(), UNSET);
        // An after that is not the parent's child answers none, the error left as it was.
        arm();
        assert_eq!(find_window_ex_w(p, t, null, null), 0);
        assert_eq!(last_error(), UNSET);
        // A handle naming no window, either way, and a destroyed parent: 1400.
        arm();
        assert_eq!(find_window_ex_w(0x1234, 0, null, null), 0);
        assert_eq!(last_error(), 1400);
        arm();
        assert_eq!(find_window_ex_w(p, 0x1234, null, null), 0);
        assert_eq!(last_error(), 1400);
        let gone = make(WS_OVERLAPPED, 0, "gone");
        destroy_window(gone);
        arm();
        assert_eq!(find_window_ex_w(gone, 0, null, null), 0);
        assert_eq!(last_error(), 1400);
    }

    /// FindWindowExA: the W search with the class name and the title converted first, an atom
    /// passed through as it is.
    ///
    /// Pins: user32.FindWindowExA
    #[test]
    fn the_find_ex_a_converts_and_searches() {
        let atom = register();
        let p = make(WS_OVERLAPPED, 0, "P1");
        let a = make(WS_CHILD, p, "one");
        let b = make(WS_CHILD, p, "two");
        let null = core::ptr::null();
        // SAFETY: the tests' own NUL-terminated strings and atom.
        unsafe {
            assert_eq!(
                find_window_ex_a(p, 0, c"F2KFindWin".as_ptr() as *const u8, null),
                a
            );
            assert_eq!(
                find_window_ex_a(
                    p,
                    a,
                    c"F2KFindWin".as_ptr() as *const u8,
                    c"two".as_ptr() as *const u8
                ),
                b
            );
            assert_eq!(
                find_window_ex_a(
                    p,
                    0,
                    atom as usize as *const u8,
                    c"two".as_ptr() as *const u8
                ),
                b
            );
            arm();
            assert_eq!(
                find_window_ex_a(p, 0, c"NoSuchClass".as_ptr() as *const u8, null),
                0
            );
            assert_eq!(last_error(), 2);
        }
    }

    /// FindWindowA/W over the same service as FindWindowEx: a class name naming no class is
    /// refused with 2, as the captures pin, and a found window answers with the last error left
    /// as it was.
    ///
    /// Pins: user32.FindWindowA, user32.FindWindowW
    #[test]
    fn the_find_window_answers_two_for_a_missing_class() {
        register();
        let t = make(WS_POPUP, 0, "top");
        let class = wide_z("F2KFindWin");
        let missing = wide_z("NoSuchClass");
        let null = core::ptr::null();
        arm();
        assert_eq!(find_window_w(missing.as_ptr(), null), 0);
        assert_eq!(last_error(), 2);
        // SAFETY: the tests' own NUL-terminated string.
        unsafe {
            arm();
            let null_a: *const u8 = core::ptr::null();
            assert_eq!(
                find_window_a(c"NoSuchClass".as_ptr() as *const u8, null_a),
                0
            );
            assert_eq!(last_error(), 2);
        }
        let top = wide_z("top");
        arm();
        assert_eq!(find_window_w(class.as_ptr(), top.as_ptr()), t);
        assert_eq!(last_error(), UNSET);
    }
}
