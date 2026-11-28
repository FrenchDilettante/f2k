//! The counted strings and the ANSI code page (`rtl::string`): the conversions kernel32's narrow
//! calls hand their strings to, and the upper-casing and number reading its resource names go
//! through, as Windows 2000's kernel32 does. A string a conversion allocates comes from the process
//! heap, and RtlFreeUnicodeString returns it there.

use rtl::status::STATUS_SUCCESS;
use rtl::string::{self, AnsiString, UnicodeString};
use rtl::sys::{self, Native};

/// The units of a caller's UNICODE_STRING.
///
/// # Safety
///
/// `string` points at a UNICODE_STRING whose buffer holds its length, aligned for `u16`, both
/// unchanged for `'a`.
pub(crate) unsafe fn caller_units<'a>(string: *const UnicodeString) -> &'a [u16] {
    // SAFETY: the caller's UNICODE_STRING (the function's contract).
    let string: &'a UnicodeString = unsafe { &*string };
    // SAFETY: its buffer holds its length (the function's contract).
    unsafe { string.units() }
}

/// A block of `size` bytes on the process heap (null when it has no room).
fn allocate(size: usize) -> *mut u8 {
    sys::process_heap()
        .alloc(&Native, 0, size)
        .map_or(core::ptr::null_mut(), |at| at as *mut u8)
}

/// RtlInitAnsiString: the counted form of a NUL-terminated string (an empty one for null).
///
/// # Safety
///
/// `destination` is writable; `source` is null or a NUL-terminated string.
#[unsafe(export_name = "f2k_export_RtlInitAnsiString")]
pub unsafe extern "system" fn rtl_init_ansi_string(
    destination: *mut AnsiString,
    source: *const u8,
) {
    // SAFETY: the caller's string, null or NUL-terminated (the function's contract).
    let string = unsafe { string::init_ansi_string(source) };
    // SAFETY: the caller's destination, writable (the function's contract).
    unsafe { destination.write(string) };
}

/// RtlInitString: RtlInitAnsiString's work (a STRING is an ANSI_STRING).
///
/// # Safety
///
/// As RtlInitAnsiString's.
#[unsafe(export_name = "f2k_export_RtlInitString")]
pub unsafe extern "system" fn rtl_init_string(destination: *mut AnsiString, source: *const u8) {
    // SAFETY: the caller's contract, RtlInitAnsiString's.
    unsafe { rtl_init_ansi_string(destination, source) };
}

/// RtlInitUnicodeString: the counted form of a NUL-terminated wide string (an empty one for null),
/// its counts truncated to their words as Windows 2000's are (see
/// `rtl::string::init_unicode_string`).
///
/// # Safety
///
/// `destination` is writable; `source` is null or a NUL-terminated UTF-16 string.
#[unsafe(export_name = "f2k_export_RtlInitUnicodeString")]
pub unsafe extern "system" fn rtl_init_unicode_string(
    destination: *mut UnicodeString,
    source: *const u16,
) {
    // SAFETY: the caller's string, null or NUL-terminated (the function's contract).
    let string = unsafe { string::init_unicode_string(source) };
    // SAFETY: the caller's destination, writable (the function's contract).
    unsafe { destination.write(string) };
}

/// RtlAnsiStringToUnicodeString: the ANSI string converted into the Unicode one, its buffer from
/// the process heap when asked (see `rtl::string::ansi_string_to_unicode_string`).
///
/// # Safety
///
/// The strings' buffers hold their lengths (and, unless allocating, the destination's its room).
#[unsafe(export_name = "f2k_export_RtlAnsiStringToUnicodeString")]
pub unsafe extern "system" fn rtl_ansi_string_to_unicode_string(
    destination: *mut UnicodeString,
    source: *const AnsiString,
    allocate_destination: u32,
) -> u32 {
    // SAFETY: the caller's strings (the function's contract).
    let destination = unsafe { &mut *destination };
    // SAFETY: as above.
    let source = unsafe { &*source };
    let allocating = allocate_destination as u8 != 0;
    // SAFETY: their buffers hold their lengths and, unless allocating, the destination's its room
    // (the function's contract).
    unsafe { string::ansi_string_to_unicode_string(destination, source, allocating, allocate) }
}

/// RtlUnicodeStringToAnsiString: the Unicode string converted into the ANSI one, its buffer from
/// the process heap when asked (see `rtl::string::unicode_string_to_ansi_string`).
///
/// # Safety
///
/// The strings' buffers hold their lengths (and, unless allocating, the destination's its room).
#[unsafe(export_name = "f2k_export_RtlUnicodeStringToAnsiString")]
pub unsafe extern "system" fn rtl_unicode_string_to_ansi_string(
    destination: *mut AnsiString,
    source: *const UnicodeString,
    allocate_destination: u32,
) -> u32 {
    // SAFETY: the caller's strings (the function's contract).
    let destination = unsafe { &mut *destination };
    // SAFETY: as above.
    let source = unsafe { &*source };
    let allocating = allocate_destination as u8 != 0;
    // SAFETY: their buffers hold their lengths and, unless allocating, the destination's its room
    // (the function's contract).
    unsafe { string::unicode_string_to_ansi_string(destination, source, allocating, allocate) }
}

/// RtlFreeUnicodeString: a string a conversion allocated, its buffer back to the process heap.
///
/// # Safety
///
/// `string` is a string a conversion allocated (or an empty one).
#[unsafe(export_name = "f2k_export_RtlFreeUnicodeString")]
pub unsafe extern "system" fn rtl_free_unicode_string(string: *mut UnicodeString) {
    // SAFETY: the caller's contract.
    string::free_unicode_string(unsafe { &mut *string }, |buffer| {
        sys::process_heap().free(&Native, 0, buffer as usize);
    });
}

/// RtlUpcaseUnicodeString: the string upper-cased into the destination, its buffer from the process
/// heap when asked, or the destination's own, which may be the source's (see
/// `rtl::string::upcase_unicode_string`).
///
/// # Safety
///
/// The source's buffer holds its length; unless allocating, the destination's holds its room.
#[unsafe(export_name = "f2k_export_RtlUpcaseUnicodeString")]
pub unsafe extern "system" fn rtl_upcase_unicode_string(
    destination: *mut UnicodeString,
    source: *const UnicodeString,
    allocate_destination: u32,
) -> u32 {
    // SAFETY: the caller's source string (the function's contract). It is read whole first: the
    // destination may be the same structure, upper-cased in place.
    let source = unsafe { source.read() };
    // SAFETY: the caller's destination string (the function's contract).
    let destination = unsafe { &mut *destination };
    let allocating = allocate_destination as u8 != 0;
    // SAFETY: the source's buffer holds its length; unless allocating, the destination's its room
    // (the function's contract).
    unsafe { string::upcase_unicode_string(destination, &source, allocating, allocate) }
}

/// RtlUnicodeStringToInteger: the number the string spells in the base (0: decimal unless a prefix
/// says otherwise), written to `value` (see `rtl::string::unicode_string_to_integer`);
/// STATUS_INVALID_PARAMETER for a base other than 0, 2, 8, 10 and 16.
///
/// # Safety
///
/// The string's buffer holds its length; `value` is writable.
#[unsafe(export_name = "f2k_export_RtlUnicodeStringToInteger")]
pub unsafe extern "system" fn rtl_unicode_string_to_integer(
    text: *const UnicodeString,
    base: u32,
    value: *mut u32,
) -> u32 {
    // SAFETY: the caller's string, its buffer holding its length (the function's contract).
    match string::unicode_string_to_integer(unsafe { caller_units(text) }, base) {
        Ok(number) => {
            // SAFETY: the caller's place.
            unsafe { value.write_unaligned(number) };
            STATUS_SUCCESS
        }
        Err(status) => status,
    }
}

/// RtlUnicodeToMultiByteN: as many of the UTF-16 bytes' units as the ANSI buffer holds, converted;
/// the bytes written (when asked). STATUS_SUCCESS.
///
/// # Safety
///
/// `multi_byte` holds `max_bytes` bytes, `unicode` holds `unicode_bytes` bytes; `bytes_written` is
/// null or writable.
#[unsafe(export_name = "f2k_export_RtlUnicodeToMultiByteN")]
pub unsafe extern "system" fn rtl_unicode_to_multi_byte_n(
    multi_byte: *mut u8,
    max_bytes: u32,
    bytes_written: *mut u32,
    unicode: *const u16,
    unicode_bytes: u32,
) -> u32 {
    // SAFETY: the caller's buffers, of the sizes given (the function's contract).
    let out = unsafe { slice_mut(multi_byte, max_bytes as usize) };
    // SAFETY: as above.
    let units = unsafe { slice(unicode, unicode_bytes as usize / 2) };
    let written = string::unicode_to_multi_byte(out, units);
    if !bytes_written.is_null() {
        // SAFETY: the caller's count.
        unsafe { bytes_written.write(written as u32) };
    }
    STATUS_SUCCESS
}

/// RtlMultiByteToUnicodeN: as many of the ANSI bytes as the UTF-16 buffer holds, converted; the
/// bytes written (when asked). STATUS_SUCCESS.
///
/// # Safety
///
/// `unicode` holds `max_bytes` bytes, `multi_byte` holds `multi_byte_bytes` bytes; `bytes_written`
/// is null or writable.
#[unsafe(export_name = "f2k_export_RtlMultiByteToUnicodeN")]
pub unsafe extern "system" fn rtl_multi_byte_to_unicode_n(
    unicode: *mut u16,
    max_bytes: u32,
    bytes_written: *mut u32,
    multi_byte: *const u8,
    multi_byte_bytes: u32,
) -> u32 {
    // SAFETY: the caller's buffers, of the sizes given (the function's contract).
    let out = unsafe { slice_mut(unicode, max_bytes as usize / 2) };
    // SAFETY: as above.
    let bytes = unsafe { slice(multi_byte, multi_byte_bytes as usize) };
    let written = string::multi_byte_to_unicode(out, bytes);
    if !bytes_written.is_null() {
        // SAFETY: the caller's count.
        unsafe { bytes_written.write(2 * written as u32) };
    }
    STATUS_SUCCESS
}

/// RtlUnicodeToMultiByteSize: the bytes the UTF-16 bytes take in the ANSI code page.
/// STATUS_SUCCESS.
///
/// # Safety
///
/// `bytes` is writable.
#[unsafe(export_name = "f2k_export_RtlUnicodeToMultiByteSize")]
pub unsafe extern "system" fn rtl_unicode_to_multi_byte_size(
    bytes: *mut u32,
    _unicode: *const u16,
    unicode_bytes: u32,
) -> u32 {
    // SAFETY: the caller's count.
    unsafe { bytes.write(string::unicode_to_multi_byte_size(unicode_bytes)) };
    STATUS_SUCCESS
}

/// The `length` units at `at` (none for a null or empty buffer).
///
/// # Safety
///
/// `at` holds `length` units.
unsafe fn slice<'a, T>(at: *const T, length: usize) -> &'a [T] {
    if at.is_null() || length == 0 {
        return &[];
    }
    // SAFETY: the caller's contract.
    unsafe { core::slice::from_raw_parts(at, length) }
}

/// The `length` units at `at`, writable (none for a null or empty buffer).
///
/// # Safety
///
/// `at` holds `length` writable units.
unsafe fn slice_mut<'a, T>(at: *mut T, length: usize) -> &'a mut [T] {
    if at.is_null() || length == 0 {
        return &mut [];
    }
    // SAFETY: the caller's contract.
    unsafe { core::slice::from_raw_parts_mut(at, length) }
}
