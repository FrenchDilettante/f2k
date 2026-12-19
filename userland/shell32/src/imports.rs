//! shell32's seam to the other system DLLs: what its code calls, imported by name as Windows 2000's
//! shell32 imports it (kernel32's global and local memory, the code page's conversions and the
//! program's own module name; user32's window longs), and the memory probe its stub routine reads
//! arguments through. The host tests replace the imports with stand-ins of the same shape
//! ([`host`]).
//!
//! Each import is wrapped once here in a safe function; the only `unsafe` the rest of the DLL's
//! code reaches for an import is here. One import is not Windows 2000's: ntdll's DbgPrint, which
//! the stub routine logs through (`scripts/compat.py` tolerates exactly that one, for the stubs'
//! log line).

use core::ffi::CStr;

#[cfg(all(target_arch = "x86", not(test)))]
mod raw {
    #[link(
        name = "kernel32",
        kind = "raw-dylib",
        import_name_type = "undecorated"
    )]
    unsafe extern "system" {
        /// SetLastError: the calling thread's last error.
        pub fn SetLastError(code: u32);
        /// RaiseException: an exception raised with the code, flags and arguments (a
        /// noncontinuable one does not return).
        pub fn RaiseException(code: u32, flags: u32, count: u32, arguments: *const usize);
        /// GlobalLock: the data's address of the block `memory` names; NULL for one naming none.
        pub fn GlobalLock(memory: usize) -> usize;
        /// GlobalUnlock: the block `memory` names unlocked.
        pub fn GlobalUnlock(memory: usize) -> u32;
        /// GlobalFree: the block `memory` names freed (a handle naming none refused).
        pub fn GlobalFree(memory: usize) -> usize;
        /// LocalAlloc: a local memory block of `bytes` bytes, as the LMEM_ `flags` ask: its
        /// handle; none when there is no room.
        pub fn LocalAlloc(flags: u32, bytes: usize) -> usize;
        /// MultiByteToWideChar: `cb` bytes of the ANSI string `src` as UTF-16 into `dst` (no
        /// room given: the units needed, the NUL included when `cb` is -1): the units written.
        pub fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            src: *const u8,
            cb: i32,
            dst: *mut u16,
            cch: i32,
        ) -> i32;
        /// WideCharToMultiByte: `cch` units of the UTF-16 string `src` as ANSI bytes into
        /// `dst` (no room given: the bytes needed, the NUL included when `cch` is -1): the bytes
        /// written.
        pub fn WideCharToMultiByte(
            code_page: u32,
            flags: u32,
            src: *const u16,
            cch: i32,
            dst: *mut u8,
            cb: i32,
            default: *const u8,
            used: *mut u32,
        ) -> i32;
        /// GetModuleFileNameW: the module `module`'s path (the program's own for NULL) into
        /// `buffer` of `size` units: its length without the NUL.
        pub fn GetModuleFileNameW(module: usize, buffer: *mut u16, size: u32) -> u32;
    }

    #[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "C" {
        /// DbgPrint: the text the format makes, to the debugger (F2K: COM1, as `F2K: debug:`
        /// lines).
        pub fn DbgPrint(format: *const u8, ...) -> u32;
    }

    #[link(name = "user32", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        /// GetWindowLongA: the window's long at `index` (GWL_EXSTYLE: its extended style).
        pub fn GetWindowLongA(hwnd: usize, index: i32) -> i32;
        /// SetWindowLongW: the window's long at `index` set; the previous value.
        pub fn SetWindowLongW(hwnd: usize, index: i32, new_long: i32) -> i32;
    }
}

#[cfg(test)]
use host as raw;
#[cfg(test)]
pub use host::Probed;
/// The caller's memory as the stub routine reads it: probed byte by byte (Windows 2000's
/// shell32 imports IsBadReadPtr, but the probe needs no import).
#[cfg(all(target_arch = "x86", not(test)))]
pub use rtl::probe::Probed;

// --- kernel32 ------------------------------------------------------------------------------------

/// SetLastError: the calling thread's last error.
pub fn set_last_error(code: u32) {
    // SAFETY: no pointers; it writes the thread's own TEB.
    unsafe { raw::SetLastError(code) }
}

/// RaiseException: `code` raised with `flags` and `arguments` (a noncontinuable exception does not
/// return to its raiser).
pub fn raise_exception(code: u32, flags: u32, arguments: &[usize]) {
    // SAFETY: the call reads the arguments' count of them.
    unsafe { raw::RaiseException(code, flags, arguments.len() as u32, arguments.as_ptr()) }
}

/// GlobalLock: the data's address of the block `memory` names; 0 for one naming none.
pub fn global_lock(memory: usize) -> usize {
    // SAFETY: kernel32 checks the handle against its table and the heap before it reads anything.
    unsafe { raw::GlobalLock(memory) }
}

/// GlobalUnlock: the block `memory` names unlocked.
pub fn global_unlock(memory: usize) {
    // SAFETY: as for `global_lock`.
    unsafe { raw::GlobalUnlock(memory) };
}

/// GlobalFree: the block `memory` names freed (a handle naming none refused by kernel32).
pub fn global_free(memory: usize) {
    // SAFETY: as for `global_lock`.
    unsafe { raw::GlobalFree(memory) };
}

/// LMEM_FIXED | LMEM_ZEROINIT: a LocalAlloc of a fixed block, zeroed.
pub const LPTR: u32 = 0x0040;

/// LocalAlloc: a local memory block of `bytes` bytes, zeroed: its handle; none when there is no
/// room.
pub fn local_alloc(bytes: usize) -> Option<usize> {
    // SAFETY: no pointers.
    let memory = unsafe { raw::LocalAlloc(LPTR, bytes) };
    (memory != 0).then_some(memory)
}

/// The ANSI code page.
pub const CP_ACP: u32 = 0;

/// MultiByteToWideChar: the NUL-terminated ANSI string at `src` into `dst` (of `cch` units):
/// the units written, the NUL included when it fits; `cch` 0 with a NULL `dst`: the units needed.
///
/// # Safety
///
/// `src` is the caller's NUL-terminated string; `dst` holds `cch` units.
pub unsafe fn multi_byte_to_wide_char(src: *const u8, cb: i32, dst: *mut u16, cch: i32) -> i32 {
    // SAFETY: the caller's buffers, of the sizes given.
    unsafe { raw::MultiByteToWideChar(CP_ACP, 0, src, cb, dst, cch) }
}

/// WideCharToMultiByte: the NUL-terminated UTF-16 string at `src` into `dst` (of `cb` bytes):
/// the bytes written, the NUL included when it fits; `cb` 0 with a NULL `dst`: the bytes needed.
///
/// # Safety
///
/// `src` is the caller's NUL-terminated string; `dst` holds `cb` bytes.
pub unsafe fn wide_char_to_multi_byte(src: *const u16, cch: i32, dst: *mut u8, cb: i32) -> i32 {
    // SAFETY: the caller's buffers, of the sizes given; no default character, none reported.
    unsafe {
        raw::WideCharToMultiByte(
            CP_ACP,
            0,
            src,
            cch,
            dst,
            cb,
            core::ptr::null(),
            core::ptr::null_mut(),
        )
    }
}

/// GetModuleFileNameW of the program's own module: its path into `buffer`: its length without
/// the NUL.
pub fn module_file_name(buffer: &mut [u16]) -> u32 {
    // SAFETY: the buffer holds its length in units; the call writes a NUL-terminated path into it.
    unsafe { raw::GetModuleFileNameW(0, buffer.as_mut_ptr(), buffer.len() as u32) }
}

// --- ntdll ---------------------------------------------------------------------------------------

/// DbgPrint of `text`, as is (through `"%s"`).
pub fn debug_print(text: &CStr) {
    // SAFETY: the format and the text are NUL-terminated; the format takes the one string.
    unsafe { raw::DbgPrint(c"%s".as_ptr().cast(), text.as_ptr().cast::<u8>()) };
}

// --- user32 --------------------------------------------------------------------------------------

/// GWL_EXSTYLE: a window's extended style, as Get/SetWindowLong take it.
pub const GWL_EXSTYLE: i32 = rtl::window::GWL_EXSTYLE;

/// GetWindowLongA of the window's extended style.
pub fn window_exstyle(hwnd: usize) -> i32 {
    // SAFETY: no pointers; the call reads the window's own record.
    unsafe { raw::GetWindowLongA(hwnd, GWL_EXSTYLE) }
}

/// SetWindowLongW of the window's extended style.
pub fn set_window_exstyle(hwnd: usize, exstyle: i32) {
    // SAFETY: as for `window_exstyle`.
    unsafe { raw::SetWindowLongW(hwnd, GWL_EXSTYLE, exstyle) };
}

/// The host tests' stand-ins, rtl's ([`rtl::host`]): the last error and the debug prints kept in
/// thread-locals, a raise a panic; beside them, stand-ins of this DLL's own kernel32 and user32
/// imports: a table of global memory blocks, a local heap over the stand-ins' process heap, the
/// code page's conversions (rtl's), the program's path and the windows' extended styles.
// non_snake_case: the stand-ins bear the Windows API names (GlobalAlloc, GetModuleFileNameW,
// ...) that their callers — the fixtures' captured imports — name; renaming them would break
// that mirror, so the lint is allowed on this module alone.
#[allow(non_snake_case)]
#[cfg(test)]
pub mod host {
    use std::cell::RefCell;
    use std::vec::Vec;

    use rtl::host::{process_heap, RtlAllocateHeap, RtlFreeHeap};
    pub use rtl::host::{DbgPrint, Probed, RaiseException, SetLastError, DEBUG_PRINTS, LAST_ERROR};

    // --- kernel32's global memory
    // ------------------------------------------------------------------
    //
    // A fixed block's handle is its data's address, as the target's are, so the stand-ins keep
    // just the live handles, over the stand-ins' process heap.

    std::thread_local! {
        /// The live global memory handles.
        pub static LIVE_GLOBALS: RefCell<Vec<usize>> = RefCell::new(Vec::new());
        /// The outstanding locks, one entry per GlobalLock not yet undone by a GlobalUnlock.
        pub static LOCKS: RefCell<Vec<usize>> = RefCell::new(Vec::new());
    }

    /// The live global memory handles.
    pub fn live_globals() -> Vec<usize> {
        LIVE_GLOBALS.with(|g| g.borrow().clone())
    }

    /// How many locks the block `memory` holds, as the stand-ins count them.
    pub fn lock_count(memory: usize) -> usize {
        LOCKS.with(|l| l.borrow().iter().filter(|&&h| h == memory).count())
    }

    /// GlobalAlloc: a block of `bytes` zeroed on the stand-ins' process heap; its handle is its
    /// address, as a fixed block's is.
    pub unsafe extern "system" fn GlobalAlloc(_flags: u32, bytes: usize) -> usize {
        // SAFETY: the stand-in heap allocates.
        let block = unsafe { RtlAllocateHeap(process_heap(), 0, bytes) as usize };
        if block != 0 {
            LIVE_GLOBALS.with(|g| g.borrow_mut().push(block));
        }
        block
    }

    /// GlobalLock: the block's data address, which a fixed block's handle already is; 0 for NULL
    /// or a freed handle. Each lock is counted until its GlobalUnlock.
    pub unsafe extern "system" fn GlobalLock(memory: usize) -> usize {
        if !LIVE_GLOBALS.with(|g| g.borrow().contains(&memory)) {
            return 0;
        }
        LOCKS.with(|l| l.borrow_mut().push(memory));
        memory
    }

    /// GlobalUnlock: one of the block's locks undone; TRUE.
    pub unsafe extern "system" fn GlobalUnlock(memory: usize) -> u32 {
        LOCKS.with(|l| {
            let mut l = l.borrow_mut();
            if let Some(at) = l.iter().position(|&h| h == memory) {
                l.swap_remove(at);
            }
        });
        1
    }

    /// GlobalFree: the block freed; 0 on success, the handle back for one naming no block.
    pub unsafe extern "system" fn GlobalFree(memory: usize) -> usize {
        if !LIVE_GLOBALS.with(|g| g.borrow().contains(&memory)) {
            return memory;
        }
        LIVE_GLOBALS.with(|g| g.borrow_mut().retain(|&h| h != memory));
        // SAFETY: a block the stand-in heap made.
        unsafe { RtlFreeHeap(process_heap(), 0, memory as *mut u8) };
        0
    }

    /// GlobalHandle: the handle of the block whose data is at `pointer` (a fixed block's handle
    /// is its address), where it is live; NULL for none.
    pub unsafe extern "system" fn GlobalHandle(pointer: usize) -> usize {
        LIVE_GLOBALS
            .with(|g| g.borrow().contains(&pointer))
            .then_some(pointer)
            .unwrap_or(0)
    }

    // --- kernel32's local memory
    // -------------------------------------------------------------------

    /// LocalAlloc: a block on the stand-ins' process heap, zeroed.
    pub unsafe extern "system" fn LocalAlloc(_flags: u32, bytes: usize) -> usize {
        // SAFETY: the stand-in heap allocates.
        unsafe { RtlAllocateHeap(process_heap(), 0, bytes) as usize }
    }

    /// LocalFree: the block freed.
    pub unsafe extern "system" fn LocalFree(memory: usize) -> usize {
        if memory == 0 {
            return 0;
        }
        // SAFETY: a block the stand-in heap made.
        unsafe { RtlFreeHeap(process_heap(), 0, memory as *mut u8) };
        0
    }

    // --- kernel32's code page conversions
    // ----------------------------------------------------------

    /// The units of `bytes` (the NUL included when `cb` is -1) as UTF-16, into `dst` of `cch`
    /// units (no room given: the units needed): the units written, the NUL included when written.
    pub unsafe extern "system" fn MultiByteToWideChar(
        _code_page: u32,
        _flags: u32,
        src: *const u8,
        cb: i32,
        dst: *mut u16,
        cch: i32,
    ) -> i32 {
        // SAFETY: the caller's buffers, of the sizes given.
        let bytes: &[u8] = unsafe {
            if cb < 0 {
                core::ffi::CStr::from_ptr(src.cast()).to_bytes_with_nul()
            } else {
                core::slice::from_raw_parts(src, cb as usize)
            }
        };
        if cch == 0 {
            return bytes.len() as i32;
        }
        // SAFETY: the caller's destination, of `cch` units.
        let out = unsafe { core::slice::from_raw_parts_mut(dst, cch as usize) };
        rtl::string::multi_byte_to_unicode(out, bytes) as i32
    }

    /// The bytes of `units` (the NUL included when `cch` is -1) as ANSI, into `dst` of `cb`
    /// bytes (no room given: the bytes needed): the bytes written, the NUL included when written.
    pub unsafe extern "system" fn WideCharToMultiByte(
        _code_page: u32,
        _flags: u32,
        src: *const u16,
        cch: i32,
        dst: *mut u8,
        cb: i32,
        _default: *const u8,
        _used: *mut u32,
    ) -> i32 {
        // SAFETY: the caller's buffers, of the sizes given.
        let units: &[u16] = unsafe {
            if cch < 0 {
                let mut len = 0;
                while *src.add(len) != 0 {
                    len += 1;
                }
                core::slice::from_raw_parts(src, len + 1)
            } else {
                core::slice::from_raw_parts(src, cch as usize)
            }
        };
        if cb == 0 {
            return units.len() as i32;
        }
        // SAFETY: the caller's destination, of `cb` bytes.
        let out = unsafe { core::slice::from_raw_parts_mut(dst, cb as usize) };
        rtl::string::unicode_to_multi_byte(out, units) as i32
    }

    // --- kernel32's module name
    // --------------------------------------------------------------------

    /// The stand-ins' program path, as GetModuleFileNameW answers for the program's own module.
    pub const MODULE_PATH: &str = "Z:\\F2K\\HOST.EXE";

    /// GetModuleFileNameW of the program's own module.
    pub unsafe extern "system" fn GetModuleFileNameW(
        _module: usize,
        buffer: *mut u16,
        size: u32,
    ) -> u32 {
        let path: Vec<u16> = MODULE_PATH.encode_utf16().collect();
        let len = path.len().min(size as usize);
        // SAFETY: the caller's buffer, of `size` units.
        unsafe { buffer.copy_from(path.as_ptr(), len) };
        len as u32
    }

    // --- user32's window longs
    // ---------------------------------------------------------------------

    std::thread_local! {
        /// The stand-ins' windows' extended styles, by handle.
        pub static WINDOW_EXSTYLES: RefCell<Vec<(usize, i32)>> = RefCell::new(Vec::new());
    }

    /// GetWindowLongA of the window's extended style (0 for an unregistered handle).
    pub unsafe extern "system" fn GetWindowLongA(window: usize, _index: i32) -> i32 {
        WINDOW_EXSTYLES.with(|w| {
            w.borrow()
                .iter()
                .find(|&&(h, _)| h == window)
                .map_or(0, |&(_, style)| style)
        })
    }

    /// SetWindowLongW of the window's extended style: the previous value.
    pub unsafe extern "system" fn SetWindowLongW(window: usize, _index: i32, new_long: i32) -> i32 {
        // SAFETY: as GetWindowLongA's.
        let previous = unsafe { GetWindowLongA(window, _index) };
        WINDOW_EXSTYLES.with(|w| {
            let mut w = w.borrow_mut();
            match w.iter().position(|&(h, _)| h == window) {
                Some(i) => core::mem::replace(&mut w[i].1, new_long),
                None => {
                    w.push((window, new_long));
                    0
                }
            }
        });
        previous
    }
}
