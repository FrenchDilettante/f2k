//! ntdll's imports: user32's lock, DbgPrint, the callback return, the SEH unwind, the status
//! mapping, csrss's servers and the code page's conversions.

use core::ffi::CStr;

use rtl::status::NtStatus;

use super::raw;

/// user32's lock over the state its threads share (the records it keeps per window,
/// [`crate::records`]): a critical section of its data, made free at the process attach
/// ([`attach_lock`]), as Windows 2000's user32 initializes its own sections there. Its holders
/// call out to nothing that could run a window procedure.
#[cfg(all(target_arch = "x86", not(test)))]
pub struct UserLock;

/// The section [`UserLock`] enters.
#[cfg(all(target_arch = "x86", not(test)))]
static USER_SECTION: rtl::critsec::CriticalSection = rtl::critsec::CriticalSection::new();

/// The process attach's: [`UserLock`]'s section made free, before any export can take it.
#[cfg(all(target_arch = "x86", not(test)))]
pub fn attach_lock() {
    // SAFETY: the section is this DLL's own 24 bytes (atomics: written in place), initialized once,
    // under the loader lock, before any thread enters it.
    unsafe {
        raw::RtlInitializeCriticalSection(core::ptr::from_ref(&USER_SECTION).cast_mut().cast())
    };
}

// SAFETY: RtlEnterCriticalSection returns once the calling thread owns the section, which no other
// thread owns until the owner's last RtlLeaveCriticalSection; its interlocked operations order one
// owner's accesses before the next's. The process attach made it free before any export ran.
#[cfg(all(target_arch = "x86", not(test)))]
unsafe impl rtl::sync::RawLock for UserLock {
    fn lock(&self) {
        // SAFETY: the section, made free at the process attach, live for the process's life.
        unsafe {
            raw::RtlEnterCriticalSection(core::ptr::from_ref(&USER_SECTION).cast_mut().cast())
        };
    }

    fn unlock(&self) {
        // SAFETY: as for `lock`; the calling thread entered it (`RawLock`'s pairing).
        unsafe {
            raw::RtlLeaveCriticalSection(core::ptr::from_ref(&USER_SECTION).cast_mut().cast())
        };
    }
}

/// DbgPrint of `text`, as is (through `"%s"`).
pub fn debug_print(text: &CStr) {
    // SAFETY: the format and the text are NUL-terminated; the format takes the one string.
    unsafe { raw::DbgPrint(c"%s".as_ptr().cast(), text.as_ptr().cast::<u8>()) };
}

/// NtCallbackReturn: the kernel's innermost user-mode callback answers `output` and `status`.
/// Returns only when none is outstanding, with the service's status.
#[cfg(all(target_arch = "x86", not(test)))]
pub fn callback_return(output: &[u8], status: u32) -> u32 {
    // SAFETY: the block is the caller's, read by the kernel before the issuer runs on.
    unsafe { raw::NtCallbackReturn(output.as_ptr(), output.len() as u32, status) }
}

/// The callback smoke's kernel entry: NtQuerySystemInformation of its class, `request` the buffer
/// and `reply` in the return length's place (a `callback-smoke` kernel writes the reply there).
#[cfg(all(target_arch = "x86", not(test)))]
pub fn smoke_query(request: &[u8], reply: &mut rtl::callback::SmokeReply) -> u32 {
    // SAFETY: the request is read and the reply written for the call's length only.
    unsafe {
        raw::NtQuerySystemInformation(
            rtl::callback::SMOKE_INFORMATION_CLASS,
            request.as_ptr(),
            request.len() as u32,
            core::ptr::from_mut(reply).cast(),
        )
    }
}

/// RtlUnwind to the SEH registration `frame`, for the exception `record` a handler of its is
/// taking (no target address: the call returns).
///
/// # Safety
///
/// `frame` is a registration on the calling thread's chain, and `record` the record its handler was
/// handed; the frames above the registration are given up.
#[cfg(all(target_arch = "x86", not(test)))]
pub unsafe fn unwind_to(frame: u32, record: u32) {
    // SAFETY: the caller's contract.
    unsafe { raw::RtlUnwind(frame, 0, record, 0) }
}

/// RtlNtStatusToDosError: the Win32 error `status` maps to.
pub fn dos_error(status: NtStatus) -> u32 {
    // SAFETY: no pointers.
    unsafe { raw::RtlNtStatusToDosError(status.0) }
}

/// CsrClientCallServer: API `api`'s data `data` sent to its server (no capture buffer: F2K's server
/// reads the client's memory where it is), as the data after the message's header; the server's
/// status, `data` as the server answered it.
pub fn call_server(api: u32, data: &mut [u8]) -> u32 {
    use rtl::pod::Pod;
    let mut message = rtl::console::CsrApiMsg::default();
    let length = data.len();
    message.data.as_bytes_mut()[..length].copy_from_slice(data);
    // SAFETY: the message is this function's own, its data as long as the length says.
    unsafe {
        raw::CsrClientCallServer(&raw mut message, core::ptr::null_mut(), api, length as u32)
    };
    data.copy_from_slice(&message.data.as_bytes()[..length]);
    message.return_value
}

/// RtlUnicodeToMultiByteN: as many of `source`'s units as `destination` holds, converted: the bytes
/// written.
pub fn unicode_to_multi_byte(destination: &mut [u8], source: &[u16]) -> usize {
    // SAFETY: the import is the conversion itself (ntdll's, or its stand-in).
    unsafe {
        rtl::string::unicode_to_multi_byte_with(raw::RtlUnicodeToMultiByteN, destination, source)
    }
}

/// RtlMultiByteToUnicodeN: as much of `source` as `destination` holds, from the ANSI code page to
/// UTF-16: the units written.
pub fn multi_byte_to_unicode(destination: &mut [u16], source: &[u8]) -> usize {
    // SAFETY: the import is the conversion itself (ntdll's, or its stand-in).
    unsafe {
        rtl::string::multi_byte_to_unicode_with(raw::RtlMultiByteToUnicodeN, destination, source)
    }
}

// jscpd:ignore-start: the conversion fakes' test, as gdi32's, by design
#[cfg(test)]
mod tests {
    use crate::imports::host;

    /// The conversion fakes take NULL with no length, as a caller may pass it, and convert
    /// nothing.
    #[test]
    fn conversions_take_null_with_no_length() {
        let mut written = 7u32;
        // SAFETY: no buffers, of no length; the count goes into the local.
        unsafe {
            host::RtlMultiByteToUnicodeN(
                core::ptr::null_mut(),
                0,
                &mut written,
                core::ptr::null(),
                0,
            )
        };
        assert_eq!(written, 0);
        written = 7;
        // SAFETY: as above.
        unsafe {
            host::RtlUnicodeToMultiByteN(
                core::ptr::null_mut(),
                0,
                &mut written,
                core::ptr::null(),
                0,
            )
        };
        assert_eq!(written, 0);
    }
} // jscpd:ignore-end
