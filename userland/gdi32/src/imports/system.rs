//! kernel32's, user32's and ntdll's imports: the last error, the system metrics, DbgPrint, the
//! code page's conversions and the process heap's blocks.

use core::ffi::CStr;

use super::{raw, ProcessHeap};

/// SetLastError: the calling thread's last error.
pub fn set_last_error(code: u32) {
    // SAFETY: no pointers; it writes the thread's own TEB.
    unsafe { raw::SetLastError(code) }
}

/// GetSystemMetrics: the system metric `index` names (winuser.h's SM_*), 0 for one it does not.
pub fn system_metric(index: i32) -> i32 {
    // SAFETY: no pointers.
    unsafe { raw::GetSystemMetrics(index) }
}

/// DbgPrint of `text`, as is (through `"%s"`).
pub fn debug_print(text: &CStr) {
    // SAFETY: the format and the text are NUL-terminated; the format takes the one string.
    unsafe { raw::DbgPrint(c"%s".as_ptr().cast(), text.as_ptr().cast::<u8>()) };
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

/// A zeroed block of `size` bytes of the process heap, kept until [`heap_free`]: its address; none
/// when the heap has no room.
pub fn heap_alloc(size: usize) -> Option<usize> {
    let at = <ProcessHeap as rtl::heap::ProcessHeap>::allocate(size.max(1));
    (!at.is_null()).then_some(at as usize)
}

/// Free a block [`heap_alloc`] answered.
pub fn heap_free(block: usize) {
    // SAFETY: a block of the process heap this DLL took, freed once (its owner's contract).
    unsafe { <ProcessHeap as rtl::heap::ProcessHeap>::free(block as *mut u8) };
}

#[cfg(test)]
mod tests {
    use crate::imports::host;

    /// The conversion fakes take NULL with no length, as a caller may pass it, converting nothing.
    #[test]
    fn conversions_take_null_with_no_length() {
        let mut written = 7u32;
        // SAFETY: no buffers, of no length; the count goes into the local.
        unsafe {
            host::RtlMultiByteToUnicodeN(
                core::ptr::null_mut(),
                0,
                &raw mut written,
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
                &raw mut written,
                core::ptr::null(),
                0,
            )
        };
        assert_eq!(written, 0);
    }
}
