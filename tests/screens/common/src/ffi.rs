//! The calls more than one screen test program makes, as user32, gdi32 and kernel32 export them,
//! and the structures they pass. A program's own `ffi` module re-exports these
//! (`pub use common::ffi::*`) beside the calls only it makes.

/// A window procedure (WNDPROC).
pub type WindowProc = extern "system" fn(usize, u32, usize, isize) -> isize;

/// MSG (28 bytes).
#[repr(C)]
#[derive(Default)]
pub struct Msg {
    pub window: usize,
    pub message: u32,
    pub wparam: usize,
    pub lparam: isize,
    pub time: u32,
    pub x: i32,
    pub y: i32,
}

/// RECT.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// POINT.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// SIZE.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Size {
    pub cx: i32,
    pub cy: i32,
}

/// PAINTSTRUCT (64 bytes).
#[repr(C)]
#[derive(Default)]
pub struct PaintStruct {
    pub dc: usize,
    pub erase: i32,
    pub paint: Rect,
    pub restore: i32,
    pub inc_update: i32,
    pub reserved: [u8; 32],
}

/// WNDCLASSW.
#[repr(C)]
pub struct WndClassW {
    pub style: u32,
    pub proc: WindowProc,
    pub class_extra: i32,
    pub window_extra: i32,
    pub instance: usize,
    pub icon: usize,
    pub cursor: usize,
    pub background: usize,
    pub menu_name: *const u16,
    pub class_name: *const u16,
}

/// WNDCLASSEXA (48 bytes).
#[repr(C)]
pub struct WndClassExA {
    pub size: u32,
    pub style: u32,
    pub proc: WindowProc,
    pub class_extra: i32,
    pub window_extra: i32,
    pub instance: usize,
    pub icon: usize,
    pub cursor: usize,
    pub background: usize,
    pub menu_name: *const u8,
    pub class_name: *const u8,
    pub small_icon: usize,
}

// The calls declared `safe` take only handles and numbers, or references to structures of their
// declared types that they read or write within, as Windows documents: a handle that names nothing
// (or the wrong kind of object) is refused by the system, never a fault in the caller's memory.
// The others take strings, buffers, structures holding addresses, a message whose parameters may
// be addresses, or a handle the program owns (CloseHandle): their callers vouch for them.

#[link(
    name = "kernel32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    pub fn GetModuleHandleA(name: *const u8) -> usize;
    pub safe fn WaitForSingleObject(handle: usize, milliseconds: u32) -> u32;
    pub fn CloseHandle(handle: usize) -> i32;
}

#[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    pub fn RegisterClassW(class: *const WndClassW) -> u16;
    pub fn CreateWindowExW(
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
    ) -> usize;
    pub fn DefWindowProcW(window: usize, message: u32, wparam: usize, lparam: isize) -> isize;
    pub safe fn GetMessageW(msg: &mut Msg, window: usize, first: u32, last: u32) -> i32;
    pub safe fn PeekMessageW(
        msg: &mut Msg,
        window: usize,
        first: u32,
        last: u32,
        flags: u32,
    ) -> i32;
    pub fn DispatchMessageW(msg: *const Msg) -> isize;
    pub fn SendMessageW(window: usize, message: u32, wparam: usize, lparam: isize) -> isize;

    pub fn RegisterClassExA(class: *const WndClassExA) -> u16;
    /// LoadCursorW with no module: `name` is an IDC_ id, never read as memory.
    pub safe fn LoadCursorW(instance: usize, name: usize) -> usize;
    pub fn CreateWindowExA(
        ex_style: u32,
        class: *const u8,
        name: *const u8,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: usize,
        menu: usize,
        instance: usize,
        param: usize,
    ) -> usize;
    pub fn DefWindowProcA(window: usize, message: u32, wparam: usize, lparam: isize) -> isize;
    pub safe fn GetMessageA(msg: &mut Msg, window: usize, first: u32, last: u32) -> i32;
    pub fn DispatchMessageA(msg: *const Msg) -> isize;

    pub safe fn TranslateMessage(msg: &Msg) -> i32;
    pub safe fn PostQuitMessage(code: i32);
    pub safe fn AdjustWindowRectEx(rect: &mut Rect, style: u32, menu: i32, ex_style: u32) -> i32;
    pub safe fn GetSystemMetrics(index: i32) -> i32;
    pub safe fn DestroyWindow(window: usize) -> i32;
    pub safe fn UpdateWindow(window: usize) -> i32;
    pub safe fn SetForegroundWindow(window: usize) -> i32;
    pub safe fn SetFocus(window: usize) -> usize;
    pub safe fn BeginPaint(window: usize, paint: &mut PaintStruct) -> usize;
    pub safe fn EndPaint(window: usize, paint: &PaintStruct) -> i32;
}

#[link(name = "gdi32", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    pub safe fn CreatePen(style: i32, width: i32, color: u32) -> usize;
    pub safe fn CreateSolidBrush(color: u32) -> usize;
    pub safe fn GetStockObject(index: i32) -> usize;
    pub safe fn SelectObject(dc: usize, object: usize) -> usize;
    pub safe fn DeleteObject(object: usize) -> i32;
    pub safe fn DeleteDC(dc: usize) -> i32;
    pub safe fn SetBkMode(dc: usize, mode: i32) -> i32;
    pub safe fn SetPixel(dc: usize, x: i32, y: i32, color: u32) -> u32;
    pub safe fn MoveToEx(dc: usize, x: i32, y: i32, previous: Option<&mut Point>) -> i32;
    pub safe fn LineTo(dc: usize, x: i32, y: i32) -> i32;
    pub safe fn Rectangle(dc: usize, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    pub safe fn Ellipse(dc: usize, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    pub safe fn RoundRect(
        dc: usize,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> i32;
    pub safe fn SaveDC(dc: usize) -> i32;
    pub safe fn RestoreDC(dc: usize, level: i32) -> i32;
    pub safe fn SetMapMode(dc: usize, mode: i32) -> i32;
    pub safe fn SetWindowExtEx(dc: usize, x: i32, y: i32, previous: Option<&mut Size>) -> i32;
    pub safe fn SetViewportExtEx(dc: usize, x: i32, y: i32, previous: Option<&mut Size>) -> i32;
    pub safe fn SetViewportOrgEx(dc: usize, x: i32, y: i32, previous: Option<&mut Point>) -> i32;
    pub fn TextOutW(dc: usize, x: i32, y: i32, string: *const u16, count: i32) -> i32;
}
