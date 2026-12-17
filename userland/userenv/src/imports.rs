//! userenv's seam to the other system DLLs: what its code calls, imported by name as Windows 2000's
//! userenv imports it (kernel32 alone, here). The host tests replace the imports with stand-ins of
//! the same shape ([`host`]).
//!
//! Each import is wrapped once here in a safe function; the only `unsafe` the rest of the DLL's
//! code reaches for an import is here.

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
        /// GetEnvironmentVariableW: the variable's value in wide characters, its length with the
        /// NUL, or the size it needs, or 0 when there is no such variable.
        pub fn GetEnvironmentVariableW(name: *const u16, buffer: *mut u16, size: u32) -> u32;
    }
}

#[cfg(test)]
use host as raw;

/// SetLastError: the calling thread's last error.
pub fn set_last_error(code: u32) {
    // SAFETY: no pointers; it writes the thread's own TEB.
    unsafe { raw::SetLastError(code) }
}

/// GetEnvironmentVariableW of `name` (NUL-terminated) into `buffer`, which holds `size` wide
/// characters: the value's length with its NUL, the size it needs when the buffer is too small, or
/// 0 when the variable is not set.
///
/// # Safety
///
/// `name` is a NUL-terminated wide string; `buffer` is writable for `size` wide characters.
pub unsafe fn get_environment_variable_w(name: *const u16, buffer: *mut u16, size: u32) -> u32 {
    // SAFETY: the caller's contract, as above.
    unsafe { raw::GetEnvironmentVariableW(name, buffer, size) }
}

/// The host tests' stand-ins: rtl's last error ([`rtl::host`]) and a process environment of the
/// tests' own, answering GetEnvironmentVariableW.
#[cfg(test)]
pub mod host {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    pub use rtl::host::{SetLastError, LAST_ERROR};

    std::thread_local! {
        /// The stand-in process environment, as wide name/value pairs.
        pub static ENV: RefCell<BTreeMap<Vec<u16>, Vec<u16>>> =
            const { RefCell::new(BTreeMap::new()) };
    }

    /// GetEnvironmentVariableW's stand-in over [`ENV`]: the value's length with its NUL, the size
    /// it needs when the buffer is too small, 0 when the variable is not set.
    #[allow(non_snake_case)]
    pub unsafe extern "system" fn GetEnvironmentVariableW(
        name: *const u16,
        buffer: *mut u16,
        size: u32,
    ) -> u32 {
        // SAFETY: the caller's NUL-terminated name.
        let name = unsafe { widestr(name) };
        let value = ENV.with(|env| env.borrow().get(&name).cloned());
        let Some(value) = value else {
            return 0;
        };
        let needed = value.len() as u32 + 1;
        if size < needed {
            return needed;
        }
        // SAFETY: the caller's buffer holds `size` wide characters.
        unsafe {
            core::ptr::copy_nonoverlapping(value.as_ptr(), buffer, value.len());
            *buffer.add(value.len()) = 0;
        }
        needed
    }

    /// The NUL-terminated wide string at `at`, as a vector without its NUL.
    ///
    /// # Safety
    ///
    /// `at` points at a NUL-terminated wide string.
    unsafe fn widestr(at: *const u16) -> Vec<u16> {
        let mut out = Vec::new();
        let mut cursor = at;
        // SAFETY: the caller's contract; the loop stops at the NUL.
        unsafe {
            while *cursor != 0 {
                out.push(*cursor);
                cursor = cursor.add(1);
            }
        }
        out
    }
}
