//! The window station services, the display settings change, the resources and the CSR call.

use std::cell::{Cell, RefCell};
use std::vec::Vec;

use rtl::status::{STATUS_INVALID_HANDLE, STATUS_SUCCESS};

use super::*;

std::thread_local! {
    /// The window station, desktop and thread the services know.
    pub static WINDOW_STATION: Cell<u32> = const { Cell::new(0x18) };
    pub static DESKTOP: Cell<u32> = const { Cell::new(0x1C) };
    /// The calling thread's id, the stand-in TEB's: unique across the test threads.
    pub static THREAD_ID: Cell<u32> = Cell::new(rtl::sys::current_thread_id());
    /// The process handles the services know (WaitForInputIdle's checks).
    pub static PROCESSES: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    /// How many win32k services were called.
    pub static SERVICES: Cell<u32> = const { Cell::new(0) };
    /// The messages CsrClientCallServer was given (the API number and the data words the
    /// length names), and the status the server answers.
    pub static SERVER_CALLS: RefCell<std::vec::Vec<(u32, std::vec::Vec<u32>)>> = const { RefCell::new(std::vec::Vec::new()) };
    pub static SERVER_ANSWER: Cell<u32> = const { Cell::new(0) };
    /// What NtUserChangeDisplaySettings was given ([`DisplayChange`]), and what it answers.
    pub static DISPLAY_CHANGES: RefCell<std::vec::Vec<DisplayChange>> = const { RefCell::new(std::vec::Vec::new()) };
    pub static DISPLAY_ANSWER: Cell<i32> = const { Cell::new(0) };
}

/// One NtUserChangeDisplaySettings call, as the stand-in read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayChange {
    pub device: Option<std::vec::Vec<u16>>,
    pub dev_mode: Option<rtl::display::DevModeW>,
    pub window: usize,
    pub flags: u32,
    pub param: usize,
}

// --- The resources -------------------------------------------------------------------------------

/// The module NULL names in the resource calls: the program's.
pub const PROGRAM: usize = 0x0040_0000;

/// A resource of the stand-ins' modules: its module (never NULL), numbered type and name, and data
/// (leaked: a module's image outlives the calls).
pub struct HostResource {
    pub module: usize,
    pub kind: u16,
    pub name: u16,
    pub data: &'static [u8],
}

std::thread_local! {
    /// The resources FindResourceExW finds, and the languages it was asked for, in order.
    pub static RESOURCES: RefCell<Vec<HostResource>> = const { RefCell::new(Vec::new()) };
    pub static RESOURCE_LANGUAGES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

/// A resource added to `module`; its data's address.
pub fn add_resource(module: usize, kind: u16, name: u16, data: &[u8]) -> usize {
    let data: &'static [u8] = std::boxed::Box::leak(data.to_vec().into_boxed_slice());
    RESOURCES.with(|resources| {
        resources.borrow_mut().push(HostResource {
            module,
            kind,
            name,
            data,
        })
    });
    data.as_ptr() as usize
}

/// FindResourceExW over [`RESOURCES`], numbered types and names, any language: the resource's
/// index plus one; otherwise ERROR_RESOURCE_TYPE_NOT_FOUND (1813) or ERROR_RESOURCE_NAME_NOT_FOUND
/// (1814), as kernel32 sets them.
pub unsafe extern "system" fn FindResourceExW(
    module: usize,
    kind: *const u16,
    name: *const u16,
    language: u32,
) -> usize {
    let module = if module == 0 { PROGRAM } else { module };
    let (kind, name) = (kind as usize, name as usize);
    assert!(
        kind >> 16 == 0 && name >> 16 == 0,
        "the stand-in serves numbers"
    );
    RESOURCE_LANGUAGES.with(|languages| languages.borrow_mut().push(language));
    RESOURCES.with(|resources| {
        let resources = resources.borrow();
        let mine = |r: &&HostResource| r.module == module && r.kind as usize == kind;
        if !resources.iter().any(|r| mine(&r)) {
            LAST_ERROR.with(|error| error.set(1813));
            return 0;
        }
        match resources
            .iter()
            .position(|r| mine(&r) && r.name as usize == name)
        {
            Some(index) => index + 1,
            None => {
                LAST_ERROR.with(|error| error.set(1814));
                0
            }
        }
    })
}

/// LoadResource: the data's address, as kernel32's handle is.
pub unsafe extern "system" fn LoadResource(_module: usize, resource: usize) -> usize {
    RESOURCES.with(|resources| resources.borrow()[resource - 1].data.as_ptr() as usize)
}

pub unsafe extern "system" fn SizeofResource(_module: usize, resource: usize) -> u32 {
    RESOURCES.with(|resources| resources.borrow()[resource - 1].data.len() as u32)
}

pub unsafe extern "system" fn LockResource(data: usize) -> usize {
    data
}

/// CsrClientCallServer: the message kept and answered with [`SERVER_ANSWER`] (its ReturnValue;
/// the API number and capture buffer as the call named them).
pub unsafe extern "system" fn CsrClientCallServer(
    message: *mut rtl::console::CsrApiMsg,
    capture_buffer: *mut u8,
    api: u32,
    length: u32,
) -> u32 {
    // SAFETY: the caller's message.
    let message = unsafe { &mut *message };
    let words = message.data[..length as usize / 4].to_vec();
    SERVER_CALLS.with(|calls| calls.borrow_mut().push((api, words)));
    let status = SERVER_ANSWER.with(Cell::get);
    message.capture_buffer = capture_buffer as usize as u32;
    message.api_number = api;
    message.return_value = status;
    status
}

/// Read as the kernel reads them: the name to its NUL, the DEVMODEW as far as its dmSize goes;
/// answers [`DISPLAY_ANSWER`].
pub unsafe extern "system" fn NtUserChangeDisplaySettings(
    device: *const u16,
    dev_mode: *const rtl::display::DevModeW,
    window: usize,
    flags: u32,
    param: usize,
) -> i32 {
    use rtl::pod::Pod;
    SERVICES.with(|count| count.set(count.get() + 1));
    // SAFETY: the tests' own name, NUL-terminated.
    let device =
        (!device.is_null()).then(|| unsafe { rtl::cstr::units_until_nul(device) }.to_vec());
    let dev_mode = (!dev_mode.is_null()).then(|| {
        // SAFETY: the tests' own DEVMODEW, at least as long as its dmSize says (capped).
        let size = unsafe { (*dev_mode).size } as usize;
        let mut copy = rtl::display::DevModeW::zeroed();
        let length = size.min(core::mem::size_of::<rtl::display::DevModeW>());
        // SAFETY: as above.
        let bytes = unsafe { core::slice::from_raw_parts(dev_mode.cast::<u8>(), length) };
        copy.as_bytes_mut()[..length].copy_from_slice(bytes);
        copy
    });
    DISPLAY_CHANGES.with(|changes| {
        changes.borrow_mut().push(DisplayChange {
            device,
            dev_mode,
            window,
            flags,
            param,
        })
    });
    DISPLAY_ANSWER.with(Cell::get)
}

pub unsafe extern "system" fn NtUserGetProcessWindowStation(window_station: *mut u32) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    // SAFETY: the caller's out-pointer.
    unsafe { window_station.write(WINDOW_STATION.with(Cell::get)) };
    0
}

pub unsafe extern "system" fn NtUserGetGuiResources(
    _process: usize,
    _flags: u32,
    count: *mut u32,
) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    // SAFETY: the caller's out-pointer.
    unsafe { count.write(0) };
    0
}

/// A process handle the stand-ins know, for WaitForInputIdle's check of the handle.
pub fn add_process(handle: usize) {
    PROCESSES.with(|processes| processes.borrow_mut().push(handle));
}

/// NtUserWaitForInputIdle: STATUS_INVALID_HANDLE for a handle naming no process the stand-ins
/// know, success for one they do (the stand-ins wait out no child's input idle).
pub unsafe extern "system" fn NtUserWaitForInputIdle(process: usize, _milliseconds: u32) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    if PROCESSES.with(|processes| processes.borrow().contains(&process)) {
        STATUS_SUCCESS
    } else {
        STATUS_INVALID_HANDLE
    }
}

pub unsafe extern "system" fn NtUserGetThreadDesktop(thread_id: u32, desktop: *mut u32) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    if thread_id != THREAD_ID.with(Cell::get) {
        return 0xC000_000D;
    }
    // SAFETY: the caller's out-pointer.
    unsafe { desktop.write(DESKTOP.with(Cell::get)) };
    0
}

/// The stand-ins' window station: its name, its type's name and its flags (WSF_VISIBLE), with the
/// kernel's lengths and statuses.
pub unsafe extern "system" fn NtUserGetObjectInformation(
    object: usize,
    index: u32,
    information: *mut u8,
    length: u32,
    needed: *mut u32,
) -> u32 {
    SERVICES.with(|count| count.set(count.get() + 1));
    let answer: std::vec::Vec<u8> = match index {
        _ if object != WINDOW_STATION.with(Cell::get) as usize => {
            // SAFETY: the caller's out-pointer.
            unsafe { needed.write(u32::MAX) };
            return 0xC000_0008;
        }
        1 => [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0].to_vec(),
        2 | 3 => {
            let text = if index == 2 {
                "WinSta0"
            } else {
                "WindowStation"
            };
            text.encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect()
        }
        _ => {
            // SAFETY: the caller's out-pointer.
            unsafe { needed.write(0) };
            return 0xC000_000D;
        }
    };
    // SAFETY: the caller's out-pointer and buffer, of the length given.
    unsafe {
        needed.write(answer.len() as u32);
        if (length as usize) < answer.len() {
            return 0xC000_0023;
        }
        core::ptr::copy_nonoverlapping(answer.as_ptr(), information, answer.len());
    }
    0
}
