//! The stand-ins' window manager ([`Wm`]) and the procedures the tests register.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::vec::Vec;

use rtl::gdi::Rect;
use rtl::status::*;
use rtl::user::*;
use rtl::winerror::{
    ERROR_CANNOT_FIND_WND_CLASS,
    ERROR_CLASS_ALREADY_EXISTS,
    ERROR_CLASS_DOES_NOT_EXIST,
    ERROR_CLASS_HAS_WINDOWS,
    ERROR_CLIPBOARD_NOT_OPEN,
    ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_ACCEL_HANDLE,
    ERROR_INVALID_CURSOR_HANDLE,
    ERROR_INVALID_INDEX,
    ERROR_INVALID_MENU_HANDLE,
    ERROR_INVALID_THREAD_ID,
    ERROR_MENU_ITEM_NOT_FOUND,
    ERROR_TLW_WITH_WSCHILD,
};

use super::*;
use crate::class::WndClassExW;

/// A window procedure, as the tests write one.
pub type WndProc = fn(u32, u32, u32, i32) -> i32;
/// A MonitorEnumProc, as the tests write one (the rectangle by value).
pub type MonitorProc = fn(u32, usize, Rect, usize) -> u32;

/// The first number a registered procedure is named by.
const FIRST_PROC: u32 = 0x0040_1000;

std::thread_local! {
    static PROCS: RefCell<Vec<WndProc>> = const { RefCell::new(Vec::new()) };
    static MONITOR_PROCS: RefCell<Vec<MonitorProc>> = const { RefCell::new(Vec::new()) };
}

/// `proc` registered: the number that names it, as a class's lpfnWndProc holds it.
pub fn procedure(proc: WndProc) -> u32 {
    PROCS.with(|procs| {
        procs.borrow_mut().push(proc);
        FIRST_PROC + 4 * (procs.borrow().len() as u32 - 1)
    })
}

/// `proc` registered: the number that names it.
pub fn monitor_procedure(proc: MonitorProc) -> u32 {
    MONITOR_PROCS.with(|procs| {
        procs.borrow_mut().push(proc);
        FIRST_PROC + 4 * (procs.borrow().len() as u32 - 1)
    })
}

/// The window procedure `proc` names, called.
pub unsafe fn call_procedure(
    proc: u32,
    window: u32,
    message: u32,
    wparam: u32,
    lparam: i32,
) -> i32 {
    let proc = PROCS.with(|procs| procs.borrow()[((proc - FIRST_PROC) / 4) as usize]);
    proc(window, message, wparam, lparam)
}

/// The MonitorEnumProc `proc` names, called.
pub unsafe fn call_monitor_procedure(
    proc: u32,
    monitor: u32,
    dc: usize,
    rect: *const Rect,
    data: usize,
) -> u32 {
    let proc = MONITOR_PROCS.with(|procs| procs.borrow()[((proc - FIRST_PROC) / 4) as usize]);
    // SAFETY: the caller's rectangle.
    proc(monitor, dc, unsafe { rect.read() }, data)
}

// --- The window manager --------------------------------------------------------------------------

/// The desktop window's handle and class atom, and the message window's handle, as the boot makes
/// them.
pub const DESKTOP_WINDOW: u32 = 0x8;
pub const DESKTOP_ATOM: u16 = 0x8001;
pub const MESSAGE_WINDOW: u32 = 0x4;
/// HWND_MESSAGE (winuser.h) as a caller passes it: the parent that makes a message-only window,
/// which the stand-ins hold as [`MESSAGE_WINDOW`].
pub const HWND_MESSAGE: u32 = -3i32 as u32;
/// The screen, the work area and a listed mode of the stand-ins' display.
pub const SCREEN: Rect = Rect {
    left: 0,
    top: 0,
    right: 640,
    bottom: 480,
};
pub const LISTED_MODE: (u32, u32) = (800, 600);

/// A refusal whose Win32 error has no NTSTATUS of its own: the error in a FACILITY_NTWIN32 status
/// (win32k's `Failure::status`).
const fn carried(error: u32) -> u32 {
    NtStatus::from_win32(error).0
}
pub const INVALID_CURSOR_HANDLE: u32 = carried(ERROR_INVALID_CURSOR_HANDLE);
pub const INVALID_MENU_HANDLE: u32 = carried(ERROR_INVALID_MENU_HANDLE);
pub const INVALID_ACCEL_HANDLE: u32 = carried(ERROR_INVALID_ACCEL_HANDLE);
pub const TLW_WITH_WSCHILD: u32 = carried(ERROR_TLW_WITH_WSCHILD);
pub const CANNOT_FIND_WND_CLASS: u32 = carried(ERROR_CANNOT_FIND_WND_CLASS);
pub const FILE_NOT_FOUND: u32 = carried(ERROR_FILE_NOT_FOUND);
pub const CLASS_ALREADY_EXISTS: u32 = carried(ERROR_CLASS_ALREADY_EXISTS);
pub const CLASS_DOES_NOT_EXIST: u32 = carried(ERROR_CLASS_DOES_NOT_EXIST);
pub const CLASS_HAS_WINDOWS: u32 = carried(ERROR_CLASS_HAS_WINDOWS);
pub const INVALID_INDEX: u32 = carried(ERROR_INVALID_INDEX);
pub const CLIPBOARD_NOT_OPEN: u32 = carried(ERROR_CLIPBOARD_NOT_OPEN);
pub const INVALID_THREAD_ID: u32 = carried(ERROR_INVALID_THREAD_ID);
pub const MENU_ITEM_NOT_FOUND: u32 = carried(ERROR_MENU_ITEM_NOT_FOUND);

/// A class the window manager holds.
#[derive(Clone, Debug)]
pub struct HostClass {
    pub atom: u16,
    pub name: Vec<u16>,
    pub class: WndClassExW,
    /// The menu name's units, when it is a string.
    pub menu: Option<Vec<u16>>,
    pub windows: u32,
    /// Registered through a narrow call: its procedure takes the narrow forms of the messages.
    pub ansi: bool,
    /// The narrow form of its procedure, which a narrow caller's windows take (0 for none).
    pub narrow: u32,
    /// Its extra bytes (cbClsExtra of them), zeroed at its registration.
    pub extra: Vec<u8>,
}

/// A window the window manager holds.
#[derive(Clone, Debug, Default)]
pub struct HostWindow {
    pub handle: u32,
    pub atom: u16,
    pub proc: u32,
    pub rect: Rect,
    pub style: u32,
    pub ex_style: u32,
    /// The parent's handle: the desktop window for a top-level window, 0 for the boot's.
    pub parent: u32,
    /// The owner's handle: the top-level window a pop-up or owned window was given, 0 for none.
    pub owner: u32,
    /// Hidden by ShowOwnedPopups rather than by the application: only such a window is shown
    /// back by ShowOwnedPopups.
    pub hidden_popup: bool,
    pub visible: bool,
    pub alive: bool,
    /// The update region's box and whether its erase is pending.
    pub update: Option<(Rect, bool)>,
    /// The procedure takes the narrow forms of the messages.
    pub ansi: bool,
    /// GWL_ID, GWL_USERDATA, GWL_HINSTANCE.
    pub id: u32,
    pub user_data: u32,
    pub instance: u32,
    /// The extra bytes (the class's cbWndExtra of them).
    pub extra: Vec<u8>,
    /// The text, as DefWindowProc set it.
    pub text: Vec<u16>,
    /// The kind NtUserSetWindowFNID marked it as, 0 for none.
    pub fnid: u32,
    /// Its properties, (atom, data), in the order they were set.
    pub props: Vec<(u16, u32)>,
    /// Its own scroll bars, once a scroll bar service changed them.
    pub scroll: Option<rtl::scroll::ScrollBars>,
}

/// A creation, as NtUserCreateWindowEx was given it: the class (its units, or its atom), the name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    pub ex_style: u32,
    pub class: Result<Vec<u16>, u16>,
    pub name: Option<Vec<u16>>,
    pub version: u32,
}

/// A sent message on its way to the calling thread.
#[derive(Clone, Copy, Debug)]
pub struct HostSent {
    pub hwnd: u32,
    pub message: u32,
    pub wparam: u32,
    pub lparam: i32,
    pub proc: u32,
}

/// The stand-ins' window manager.
#[derive(Debug, Default)]
pub struct Wm {
    pub classes: Vec<HostClass>,
    pub next_atom: u16,
    pub windows: Vec<HostWindow>,
    pub created: Vec<Created>,
    /// Messages sent to the calling thread's windows, not yet delivered ([`deliver_sent`]).
    pub sent: VecDeque<HostSent>,
    /// The procedures' answers to the callbacks, by message, in order.
    pub answers: Vec<(u32, i32)>,
    pub posted: VecDeque<Msg>,
    /// The posted messages' extra information, in step with `posted` (an input event's; 0 for a
    /// post).
    pub posted_extra: VecDeque<u32>,
    pub quit: Option<u32>,
    pub dcs: Vec<u32>,
    /// The memory DCs made (CreateCompatibleDC's), kept apart from the DCs the GetDC stand-ins
    /// hand out: the canvas draws on its one DC alone.
    pub mem_dcs: Vec<u32>,
    /// The system colors SetSysColors set, in order.
    pub colors: Vec<(u32, u32)>,
    /// The work area SPI_GETWORKAREA answers and SPI_SETWORKAREA sets (the screen's until set).
    pub work_area: Rect,
    /// The calling thread's focus and active windows, and the foreground window (0 for none).
    pub focus: u32,
    pub active: u32,
    pub foreground: u32,
    /// The time and position (x low, y high) of the last message read, and its extra information.
    pub message_time: u32,
    pub message_pos: u32,
    pub message_extra_info: u32,
    /// The calling thread's capture window (0 for none), the cursor's position (x low, y high)
    /// and shape.
    pub capture: u32,
    pub cursor_pos: u32,
    pub cursor: u32,
    /// ShowCursor's display count (the kernel's starts at -1: [`Wm::boot`]).
    pub cursor_level: i32,
    /// The double-click time (0 for the default, 500) and the buttons' swap.
    pub double_click: u32,
    pub swapped: bool,
}

std::thread_local! {
    pub static WM: RefCell<Wm> = RefCell::new(Wm::boot());
}

impl Wm {
    /// The boot's window manager: the message window and the desktop window, nothing else.
    fn boot() -> Wm {
        // Each test thread's class atoms come from their own block of the global atom range:
        // an atom a process-global slot names must not repeat across threads.
        static NEXT_ATOM_BLOCK: std::sync::atomic::AtomicU32 =
            std::sync::atomic::AtomicU32::new(0xC010);
        let next_atom =
            NEXT_ATOM_BLOCK.fetch_add(0x40, std::sync::atomic::Ordering::Relaxed) as u16;
        let mut wm = Wm {
            next_atom,
            cursor_level: -1,
            work_area: SCREEN,
            ..Wm::default()
        };
        for (handle, atom) in [(MESSAGE_WINDOW, 0xC000), (DESKTOP_WINDOW, DESKTOP_ATOM)] {
            wm.windows.push(HostWindow {
                handle,
                atom,
                proc: 0,
                rect: SCREEN,
                style: 0x8000_0000,
                ex_style: 0,
                parent: 0,
                visible: handle == DESKTOP_WINDOW,
                alive: true,
                update: None,
                ..HostWindow::default()
            });
        }
        wm
    }

    pub(super) fn window(&mut self, handle: usize) -> Result<&mut HostWindow, u32> {
        self.windows
            .iter_mut()
            .find(|w| w.alive && w.handle as usize == handle && handle != 0)
            .ok_or(STATUS_INVALID_HANDLE)
    }

    /// A message with no payload sent to `hwnd`'s procedure.
    pub(super) fn send(&mut self, hwnd: u32, message: u32, wparam: u32, lparam: i32) {
        let proc = self.window(hwnd as usize).map_or(0, |w| w.proc);
        self.sent.push_back(HostSent {
            hwnd,
            message,
            wparam,
            lparam,
            proc,
        });
    }

    /// A message posted to the calling thread's queue, with its extra information (`extra_info`:
    /// an input event's; 0 for a post).
    pub fn post(&mut self, msg: Msg, extra_info: u32) {
        self.posted.push_back(msg);
        self.posted_extra.push_back(extra_info);
    }

    /// The posted messages all gone.
    pub fn clear_posted(&mut self) {
        self.posted.clear();
        self.posted_extra.clear();
    }

    /// The focus to `new`: WM_KILLFOCUS to the window that had it, WM_SETFOCUS to `new`.
    pub(super) fn move_focus(&mut self, new: u32) {
        let old = self.focus;
        if old == new {
            return;
        }
        self.focus = new;
        if old != 0 {
            self.send(old, WM_KILLFOCUS, new, 0);
        }
        if new != 0 {
            self.send(new, WM_SETFOCUS, old, 0);
        }
    }

    /// `new` made the active window: WM_NCACTIVATE and WM_ACTIVATE to the window that was and to
    /// `new`, as the kernel sends them.
    pub(super) fn activate(&mut self, new: u32) {
        let old = self.active;
        if old == new {
            return;
        }
        if old != 0 {
            self.send(old, WM_NCACTIVATE, 0, 0);
            self.send(old, WM_ACTIVATE, WA_INACTIVE, new as i32);
        }
        self.active = new;
        self.foreground = new;
        if new != 0 {
            self.send(new, WM_NCACTIVATE, 1, 0);
            self.send(new, WM_ACTIVATE, WA_ACTIVE, old as i32);
        }
    }

    pub(super) fn class(&mut self, name: &Result<Vec<u16>, u16>) -> Option<&mut HostClass> {
        self.classes.iter_mut().find(|c| match name {
            Ok(units) => same_name(&c.name, units),
            Err(atom) => c.atom == *atom,
        })
    }

    /// A new DC's handle, unique across the tests' threads: they share user32's table of DCs.
    pub(super) fn new_dc(&mut self) -> u32 {
        let dc = self.next_dc();
        self.dcs.push(dc);
        dc
    }

    /// A new memory DC's handle, from the same counter, kept in [`Wm::mem_dcs`] apart from the
    /// DCs the GetDC stand-ins hand out.
    pub(super) fn new_mem_dc(&mut self) -> u32 {
        let dc = self.next_dc();
        self.mem_dcs.push(dc);
        dc
    }

    /// A fresh DC handle.
    fn next_dc(&mut self) -> u32 {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x100);
        NEXT.fetch_add(4, std::sync::atomic::Ordering::Relaxed) + 4
    }

    /// A new window's handle, unique across the tests' threads: the process-global state (as
    /// the menu loop's owner) compares handles, so no two threads' windows may share one.
    pub(super) fn new_window_handle(&mut self) -> u32 {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x20);
        NEXT.fetch_add(4, std::sync::atomic::Ordering::Relaxed)
    }
}

/// The stand-ins' callbacks: the messages sent to the calling thread's windows (or another
/// thread's, as a test queues them), delivered to their procedures in order once the stand-in
/// releases the window manager, as win32k calls back from inside its services; the answers
/// recorded.
pub fn deliver_sent() {
    while let Some(sent) = WM.with(|wm| wm.borrow_mut().sent.pop_front()) {
        let msg = Msg {
            hwnd: sent.hwnd,
            message: sent.message,
            wparam: sent.wparam,
            lparam: sent.lparam,
            ..Msg::default()
        };
        let answer = crate::message::invoke(sent.proc, msg, false);
        WM.with(|wm| wm.borrow_mut().answers.push((sent.message, answer)));
    }
}

/// Run `f` on the window manager.
pub fn wm<R>(f: impl FnOnce(&mut Wm) -> R) -> R {
    SERVICES.with(|count| count.set(count.get() + 1));
    WM.with(|wm| f(&mut wm.borrow_mut()))
}

/// Whether two class names match, as win32k's class atoms do ([`rtl::text::same_atom_name`]).
pub(super) fn same_name(a: &[u16], b: &[u16]) -> bool {
    rtl::text::same_atom_name(a.iter().copied(), b.iter().copied())
}

/// A name argument: a string's units (read to its NUL), or an integer atom.
pub(super) fn name_at(raw: usize) -> Result<Vec<u16>, u16> {
    if raw >> 16 == 0 {
        return Err(raw as u16);
    }
    // SAFETY: the tests' own NUL-terminated string.
    Ok(unsafe { rtl::cstr::units_until_nul(raw as *const u16) }.to_vec())
}

/// The status of a stand-in's answer.
pub(super) fn status(answer: Result<(), u32>) -> u32 {
    answer.err().unwrap_or(STATUS_SUCCESS)
}

/// gdi32's DeleteDC of a DC the GetDC stand-ins handed out, or a memory DC of CreateCompatibleDC's.
pub unsafe extern "system" fn DeleteDC(handle: usize) -> u32 {
    wm(|wm| {
        let at = wm.dcs.iter().position(|&dc| dc as usize == handle);
        let mem = wm.mem_dcs.iter().position(|&dc| dc as usize == handle);
        match (at, mem) {
            (Some(at), _) => {
                wm.dcs.remove(at);
                1
            }
            (None, Some(at)) => {
                wm.mem_dcs.remove(at);
                1
            }
            (None, None) => 0,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::class::{register_class_a, WndClass};
    use crate::window::create_window_ex_a;

    fn proc(_window: u32, _message: u32, _wparam: u32, _lparam: i32) -> i32 {
        0
    }

    /// A class of the tests' own registered and a window of it made on the calling thread: the
    /// class's atom and the window's handle.
    fn window() -> (u16, usize) {
        let class = WndClass {
            wnd_proc: procedure(proc) as usize,
            class_name: c"f2khostwm".as_ptr() as usize,
            ..WndClass::default()
        };
        // SAFETY: a WNDCLASSA of the tests' own, with its name, and the creation's name.
        unsafe {
            let atom = register_class_a(&class);
            let window = create_window_ex_a(
                0,
                c"f2khostwm".as_ptr().cast(),
                c"host".as_ptr().cast(),
                0x8000_0000,
                0,
                0,
                320,
                200,
                0,
                0,
                0,
                0,
            );
            (atom, window)
        }
    }

    /// The values a process-global slot stores must not repeat across the host test threads:
    /// the window handles and class atoms each thread's window manager hands out, and the
    /// thread ids the stand-in TEBs carry, are unique process-wide.
    #[test]
    fn handles_atoms_and_thread_ids_are_unique_across_threads() {
        let mine = window();
        let other = std::thread::spawn(window).join().unwrap();
        assert_ne!(mine.0, other.0, "two threads' classes share an atom");
        assert_ne!(mine.1, other.1, "two threads' windows share a handle");
        let other_id = std::thread::spawn(rtl::sys::current_thread_id)
            .join()
            .unwrap();
        assert_ne!(
            rtl::sys::current_thread_id(),
            other_id,
            "two threads share a thread id"
        );
    }
}
