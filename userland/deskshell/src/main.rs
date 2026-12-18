//! deskshell.exe (the desktop shell): F2K's desktop shell process. It sets the graphics
//! mode, creates the bar — a WS_POPUP tool window docked to the bottom screen edge, as thick as
//! the start button plus its frame strip — and reserves the bar's strip of the work area through
//! SystemParametersInfo(SPI_SETWORKAREA), the appbar subtraction. It then runs the bar's message
//! loop until the window is closed, and on exit restores the work area to what it held before
//! the reservation, so the session is not left with a reduced work area and no bar. The bar's
//! rect (read back), the work area (read back after the reservation) and the restore print on
//! the standard output, so a boot's COM1 carries the evidence (tests/core/test_deskshell.py).
//! The geometry, reservation and restore rules are deskshell's library, host-tested; this
//! program only makes the calls.

#![no_std]
#![no_main]

use deskshell::{Edge, Rect};
use exe::winuser::{COLOR_3DFACE, PM_NOREMOVE, WM_CLOSE, WM_DESTROY, WS_POPUP, WS_VISIBLE};

exe::entry!(main);

/// The calls the shell makes, as user32 and kernel32 export them.
mod ffi {
    /// A window procedure.
    pub type WindowProc = extern "system" fn(usize, u32, usize, isize) -> isize;

    /// MSG (28 bytes).
    #[repr(C)]
    #[derive(Default)]
    pub struct Message {
        pub hwnd: usize,
        pub msg: u32,
        pub wparam: usize,
        pub lparam: isize,
        pub time: u32,
        pub pt_x: i32,
        pub pt_y: i32,
    }

    /// RECT, as the calls read and write it.
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct WinRect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    /// WNDCLASSW.
    #[repr(C)]
    pub struct WindowClass {
        pub style: u32,
        pub window_proc: WindowProc,
        pub class_bytes: i32,
        pub window_bytes: i32,
        pub module: usize,
        pub icon: usize,
        pub cursor: usize,
        pub background_brush: usize,
        pub menu_name: *const u16,
        pub class_name: *const u16,
    }

    #[link(
        name = "kernel32",
        kind = "raw-dylib",
        import_name_type = "undecorated"
    )]
    unsafe extern "system" {
        pub fn GetModuleHandleA(name: *const u8) -> usize;
    }

    #[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        pub fn RegisterClassW(class: *const WindowClass) -> u16;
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
        pub fn DestroyWindow(window: usize) -> i32;
        pub fn GetWindowRect(window: usize, rect: *mut WinRect) -> i32;
        pub fn SetForegroundWindow(window: usize) -> i32;
        pub fn GetSystemMetrics(index: i32) -> i32;
        pub fn SystemParametersInfoW(action: u32, ui_param: u32, param: usize, win_ini: u32)
            -> u32;
        pub fn GetMessageW(msg: *mut Message, window: usize, first: u32, last: u32) -> i32;
        pub fn PeekMessageW(
            msg: *mut Message,
            window: usize,
            first: u32,
            last: u32,
            flags: u32,
        ) -> i32;
        pub fn TranslateMessage(msg: *const Message) -> i32;
        pub fn DispatchMessageW(msg: *const Message) -> isize;
        pub fn PostQuitMessage(code: i32);
    }
}

/// WS_EX_TOOLWINDOW: a tool window (no caption buttons, never in the task list).
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
/// WS_CLIPCHILDREN.
const WS_CLIPCHILDREN: u32 = 0x0200_0000;

/// The system metrics the geometry is derived from (winuser.h's SM_*).
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;
const SM_CXBORDER: i32 = 5;
const SM_CYBORDER: i32 = 6;
const SM_CXDLGFRAME: i32 = 7;
const SM_CYDLGFRAME: i32 = 8;
const SM_CYSIZE: i32 = 31;
const SM_CXEDGE: i32 = 45;
const SM_CYEDGE: i32 = 46;

/// SystemParametersInfo's actions and flags (winuser.h's).
const SPI_SETWORKAREA: u32 = 0x002F;
const SPI_GETWORKAREA: u32 = 0x0030;
const SPIF_SENDWININICHANGE: u32 = 0x0002;

/// The bar's window class.
const CLASS_NAME: &[u8] = b"DeskShellBar";

/// The bar's procedure: WM_CLOSE destroys the bar, its WM_DESTROY ends the loop; the rest is
/// DefWindowProcW's (which erases the client area with the class's background brush).
extern "system" fn bar_procedure(
    window: usize,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match message {
        WM_CLOSE => {
            // SAFETY: the bar's own window, handed over by the window manager.
            unsafe { ffi::DestroyWindow(window) };
            0
        }
        WM_DESTROY => {
            // SAFETY: no arguments.
            unsafe { ffi::PostQuitMessage(0) };
            0
        }
        // SAFETY: the message as the window manager handed it over.
        _ => unsafe { ffi::DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// A metric read through GetSystemMetrics.
fn metric(index: i32) -> i32 {
    // SAFETY: a metric index, which the call only reads.
    unsafe { ffi::GetSystemMetrics(index) }
}

/// The screen's rect, from the metrics.
fn screen_rect() -> Rect {
    Rect {
        left: 0,
        top: 0,
        right: metric(SM_CXSCREEN),
        bottom: metric(SM_CYSCREEN),
    }
}

/// The graphics mode set: 640x480x32, or the display's current mode where it has no 640x480.
/// The DISP_CHANGE code on failure.
fn set_graphics_mode() -> Result<(), i32> {
    let (width, height, bits) = deskshell::MODE;
    match exe::change_display_mode(width, height, bits) {
        Ok(()) => Ok(()),
        Err(code) => match deskshell::fallback_mode(code, exe::current_display_mode()) {
            Some((width, height, bits)) => exe::change_display_mode(width, height, bits),
            None => Err(code),
        },
    }
}

/// A WinRect as the library's Rect.
fn rect_of(raw: ffi::WinRect) -> Rect {
    Rect {
        left: raw.left,
        top: raw.top,
        right: raw.right,
        bottom: raw.bottom,
    }
}

/// The library's Rect as a WinRect.
fn win_rect_of(rect: Rect) -> ffi::WinRect {
    ffi::WinRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    }
}

/// The work area read through SPI_GETWORKAREA; None when the call fails.
fn work_area() -> Option<Rect> {
    let mut area = ffi::WinRect::default();
    // SAFETY: `area` is a writable RECT of the caller's, which lives for the call.
    (unsafe { ffi::SystemParametersInfoW(SPI_GETWORKAREA, 0, &raw mut area as usize, 0) } != 0)
        .then(|| rect_of(area))
}

/// The work area published through SPI_SETWORKAREA, uiParam 1 and SPIF_SENDWININICHANGE (the
/// desktop window exists), as a shell publishes it; false when the call fails.
fn publish_work_area(area: Rect) -> bool {
    let mut raw = win_rect_of(area);
    // SAFETY: `raw` is a writable RECT of the caller's, which lives for the call.
    (unsafe {
        ffi::SystemParametersInfoW(
            SPI_SETWORKAREA,
            1,
            &raw mut raw as usize,
            SPIF_SENDWININICHANGE,
        )
    }) != 0
}

/// The restore on exit: the work area back to `original`, the rect it held before the
/// reservation, but only while it still holds what this shell published — the library's
/// [`deskshell::restore_target`] rule. The evidence line prints on the standard output; a failed
/// call prints on the standard error and ends with [`deskshell::NO_RESERVATION`].
fn restore_work_area(published: Rect, original: Rect) -> Result<(), u32> {
    let Some(current) = work_area() else {
        let _ = exe::stderr().print(format_args!(
            "deskshell: the work area cannot be read back\r\n"
        ));
        return Err(deskshell::NO_RESERVATION);
    };
    let Some(target) = deskshell::restore_target(current, published, original) else {
        say(format_args!(
            "deskshell: work area changed since the reservation, left as {},{} {},{}\r\n",
            current.left, current.top, current.right, current.bottom
        ));
        return Ok(());
    };
    if !publish_work_area(target) {
        let _ = exe::stderr().print(format_args!(
            "deskshell: the work area cannot be restored\r\n"
        ));
        return Err(deskshell::NO_RESERVATION);
    }
    let Some(restored) = work_area() else {
        let _ = exe::stderr().print(format_args!(
            "deskshell: the work area cannot be read back\r\n"
        ));
        return Err(deskshell::NO_RESERVATION);
    };
    say(format_args!(
        "deskshell: work area restored {},{} {},{}\r\n",
        restored.left, restored.top, restored.right, restored.bottom
    ));
    Ok(())
}

/// A line on the standard output; the printing itself is best-effort.
fn say(args: core::fmt::Arguments<'_>) {
    let _ = exe::stdout().print(args);
}

/// A failure: its message on the standard error, and the shell's exit code for it.
fn fail(code: u32, message: core::fmt::Arguments<'_>) -> u32 {
    let _ = exe::stderr().print(message);
    code
}

fn main() -> u32 {
    if let Err(code) = set_graphics_mode() {
        return fail(
            deskshell::NO_GRAPHICS,
            format_args!("deskshell: the graphics mode cannot be set (DISP_CHANGE {code})\r\n"),
        );
    }

    // The bar's geometry, from the metrics: the start button's height plus the frame strip is
    // the thickness; the rect is the screen's widened by the edge metrics, cut on the bottom
    // edge by the thickness; the work area is the screen's less the bar's band.
    let screen = screen_rect();
    let edge_metrics = (metric(SM_CXEDGE), metric(SM_CYEDGE));
    let button = deskshell::start_button_height(metric(SM_CYSIZE), edge_metrics.1);
    let thickness = deskshell::bar_thickness(button, metric(SM_CYDLGFRAME), metric(SM_CYBORDER));
    let width = 2 * (metric(SM_CXDLGFRAME) + metric(SM_CXBORDER));
    let bar = deskshell::stuck_rect(screen, (width, thickness), edge_metrics, Edge::Bottom);
    let work = deskshell::reduced_work_area(screen, bar, Edge::Bottom);

    // The bar's class, its background the button-face colour, and the bar itself: a WS_POPUP
    // tool window at the docked rect.
    let mut class_name = [0u16; 16];
    exe::ascii_into(&mut class_name, CLASS_NAME);
    // SAFETY: the module handle of this process, with a null name.
    let module = unsafe { ffi::GetModuleHandleA(core::ptr::null()) };
    let class = ffi::WindowClass {
        style: 0,
        window_proc: bar_procedure,
        class_bytes: 0,
        window_bytes: 0,
        module,
        icon: 0,
        cursor: 0,
        background_brush: COLOR_3DFACE + 1,
        menu_name: core::ptr::null(),
        class_name: class_name.as_ptr(),
    };
    // SAFETY: the class structure and its name, which live for the call.
    if unsafe { ffi::RegisterClassW(&raw const class) } == 0 {
        return fail(
            deskshell::NO_BAR,
            format_args!("deskshell: the bar's class cannot be registered\r\n"),
        );
    }
    // SAFETY: the class's name, which lives for the call; no title, parent, menu or data.
    let bar_window = unsafe {
        ffi::CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            core::ptr::null(),
            WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN,
            bar.left,
            bar.top,
            bar.width(),
            bar.height(),
            0,
            0,
            module,
            0,
        )
    };
    if bar_window == 0 {
        return fail(
            deskshell::NO_BAR,
            format_args!("deskshell: the bar window cannot be made\r\n"),
        );
    }

    // The work area as it stood before the reservation, to restore on exit.
    let Some(original) = work_area() else {
        return fail(
            deskshell::NO_RESERVATION,
            format_args!("deskshell: the work area cannot be read\r\n"),
        );
    };
    // The reservation: the reduced work area published through SPI_SETWORKAREA, uiParam 1 and
    // SPIF_SENDWININICHANGE (the desktop window exists), as a shell publishes it.
    if !publish_work_area(work) {
        return fail(
            deskshell::NO_RESERVATION,
            format_args!("deskshell: the work area cannot be reserved\r\n"),
        );
    }

    // The evidence, read back: the bar's rect and the work area the reservation left. A failed
    // read-back is a loud failure, never a zero rect printed as evidence.
    let mut rect = ffi::WinRect::default();
    // SAFETY: `rect` is a writable RECT of the caller's; the window is the bar's own.
    if unsafe { ffi::GetWindowRect(bar_window, &raw mut rect) } == 0 {
        return fail(
            deskshell::NO_RESERVATION,
            format_args!("deskshell: the bar's rect cannot be read back\r\n"),
        );
    }
    let Some(readback) = work_area() else {
        return fail(
            deskshell::NO_RESERVATION,
            format_args!("deskshell: the work area cannot be read back\r\n"),
        );
    };
    say(format_args!(
        "deskshell: bar {},{} {},{}\r\n",
        rect.left, rect.top, rect.right, rect.bottom
    ));
    say(format_args!(
        "deskshell: work area {},{} {},{}\r\n",
        readback.left, readback.top, readback.right, readback.bottom
    ));

    // The bar takes the foreground, so a close key reaches it.
    // SAFETY: the bar's own window.
    unsafe { ffi::SetForegroundWindow(bar_window) };

    // The message loop, until WM_QUIT; the ready line prints once the queue first drains (the
    // bar painted). GetMessageW's -1 (a queue read error) is a loud failure, not a clean quit.
    let mut said = false;
    let mut queue_failed = false;
    let mut msg = ffi::Message::default();
    loop {
        // SAFETY: `msg` is the caller's writable message structure.
        if unsafe { ffi::PeekMessageW(&raw mut msg, 0, 0, 0, PM_NOREMOVE) } == 0 && !said {
            said = true;
            say(format_args!("deskshell: ready\r\n"));
        }
        // SAFETY: `msg` is the caller's writable message structure.
        let got = unsafe { ffi::GetMessageW(&raw mut msg, 0, 0, 0) };
        if got == -1 {
            queue_failed = true;
            break;
        }
        if got == 0 {
            break;
        }
        // SAFETY: the message GetMessageW handed over.
        unsafe { ffi::TranslateMessage(&raw const msg) };
        // SAFETY: the message GetMessageW handed over.
        unsafe { ffi::DispatchMessageW(&raw const msg) };
    }

    // The restore on exit, on both paths out of the loop: the work area back to what it held
    // before the reservation, so the session is not left with a reduced work area and no bar.
    let restored = restore_work_area(work, original);
    if queue_failed {
        return fail(
            deskshell::NO_QUEUE,
            format_args!("deskshell: the message queue cannot be read\r\n"),
        );
    }
    match restored {
        Ok(()) => 0,
        Err(code) => code,
    }
}
