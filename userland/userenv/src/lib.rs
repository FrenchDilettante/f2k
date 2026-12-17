//! userenv's user-mode code: the profile and environment exports winlogon's logon setup calls —
//! LoadUserProfileA/W and UnloadUserProfile, the profile-directory queries ([`profile`]),
//! CreateEnvironmentBlock, DestroyEnvironmentBlock and ExpandEnvironmentStringsForUserA/W
//! ([`environment`]), and the policy and GPO entry points ([`policy`]). F2K has no roaming
//! profiles and no group policy, so the profile calls refuse the tokens they cannot validate,
//! the directory queries answer the one profile tree the system carries, an environment block
//! is created empty, and the policy/GPO calls succeed as no-ops or refuse, as the runtime capture
//! pins.
//!
//! An export here is an `extern "system"` function named `f2k_export_<Name>`, which the DLL's
//! module-definition file exports under its name (build-support/stubs.rs finds them; the export
//! spec declares it `impl = { native = "<Name>" }`). The DLL (src/main.rs) links this library; the
//! host tests run its code directly.

#![cfg_attr(not(test), no_std)]

pub mod imports;

mod environment;
mod policy;
mod profile;

// The exports' descriptions (`spec`), generated from exports.toml (tools/exportgen).
include!(concat!(env!("OUT_DIR"), "/exports.rs"));

/// FALSE with the last error set.
pub(crate) fn fail(code: u32) -> u32 {
    imports::set_last_error(code);
    0
}

/// The scan's bound, in units: a source longer than the expansion buffer does not fit, and the
/// expand calls refuse it with ERROR_INSUFFICIENT_BUFFER rather than read past it.
pub(crate) const SCAN_MAX: usize = 4096;

/// The NUL-terminated wide string at `at`, as a vector without its NUL, or None when no NUL turns
/// up within [`SCAN_MAX`] units.
///
/// # Safety
///
/// `at` points at a wide string.
pub(crate) unsafe fn widestr(at: *const u16) -> Option<heapless_vec::Vec<u16>> {
    let mut out = heapless_vec::Vec::new();
    for i in 0..SCAN_MAX {
        // SAFETY: the caller's contract; the loop stops at the NUL or the bound.
        let c = unsafe { *at.wrapping_add(i) };
        if c == 0 {
            return Some(out);
        }
        out.push(c);
    }
    None
}

/// The NUL-terminated ANSI string at `at`, as a vector without its NUL, or None when no NUL turns
/// up within [`SCAN_MAX`] bytes.
///
/// # Safety
///
/// `at` points at an ANSI string.
pub(crate) unsafe fn anstr(at: *const u8) -> Option<heapless_vec::Vec<u8>> {
    let mut out = heapless_vec::Vec::new();
    for i in 0..SCAN_MAX {
        // SAFETY: the caller's contract; the loop stops at the NUL or the bound.
        let c = unsafe { *at.wrapping_add(i) };
        if c == 0 {
            return Some(out);
        }
        out.push(c);
    }
    None
}

/// A small fixed vector, so the no-std DLL needs no heap for its strings.
pub(crate) mod heapless_vec {
    pub struct Vec<T> {
        buf: [T; 4096],
        len: usize,
    }

    impl<T: Copy + Default> Vec<T> {
        pub fn new() -> Self {
            Self {
                buf: [T::default(); 4096],
                len: 0,
            }
        }

        pub fn push(&mut self, value: T) {
            if self.len < self.buf.len() {
                self.buf[self.len] = value;
                self.len += 1;
            }
        }

        pub fn as_ptr(&self) -> *const T {
            self.buf.as_ptr()
        }

        pub fn as_slice(&self) -> &[T] {
            &self.buf[..self.len]
        }
    }
}
