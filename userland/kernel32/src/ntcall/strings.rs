//! Strings through the ANSI code page, upper case and integers.

use core::ptr::NonNull;

use super::seam::{checked, written, NtStatus};
use crate::edge::{InStr, OutBuf};
use crate::nt::{self, UnicodeString};

/// RtlMultiByteToUnicodeN: ANSI bytes into UTF-16 units (code page 1252: one unit a byte), as many
/// as `out` holds; the units written.
pub fn multi_byte_to_unicode(out: &mut [u16], bytes: &[u8]) -> usize {
    let mut written = 0u32;
    // SAFETY: ntdll's export, into the buffer and from the bytes, of the sizes given.
    unsafe {
        nt::RtlMultiByteToUnicodeN(
            out.as_mut_ptr(),
            (2 * out.len()) as u32,
            &raw mut written,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    written as usize / 2
}

/// RtlUnicodeToMultiByteN: `units` narrowed through the ANSI code page into the caller's buffer
/// from byte `at` on. The code page is one byte a character: the buffer takes as many bytes as
/// there are units.
///
/// # Panics
///
/// When the units run past the buffer: the callers check the room first.
pub fn unicode_to_multi_byte(out: &mut OutBuf<'_, u8>, at: usize, units: &[u16]) {
    if units.is_empty() {
        return;
    }
    assert!(
        at <= out.len() && units.len() <= out.len() - at,
        "a write past the caller's buffer"
    );
    if out.is_null() {
        // A null buffer given a size: the platform's conversion writes through it and faults the
        // caller (ExpandEnvironmentStringsA with a NULL buffer, the runtime capture's envnull);
        // ntdll's takes a null buffer for none, so the fault is the edge's own write. The address
        // goes through black_box: a store the compiler sees is to null it may drop as unreachable.
        let address = core::hint::black_box(out.as_mut_ptr());
        // SAFETY: the caller's buffer (the edge's contract: an address it cannot reach faults it,
        // as on the platform).
        unsafe { address.wrapping_add(at).write_volatile(0) };
    }
    // SAFETY: ntdll's export, over the units and into the caller's buffer (the edge's contract),
    // `units.len()` bytes from `at`, inside it (checked above).
    unsafe {
        nt::RtlUnicodeToMultiByteN(
            out.as_mut_ptr().wrapping_add(at),
            units.len() as u32,
            core::ptr::null_mut(),
            units.as_ptr(),
            (2 * units.len()) as u32,
        )
    };
}

/// RtlUnicodeStringToAnsiString into a caller's buffer: `units` narrowed through the ANSI code
/// page over an ANSI_STRING whose room is the buffer's — what fits, terminated when the room
/// allows (ntdll's answer, a cut string's status, goes unused, as Windows 2000's FindFirstFileA
/// leaves it).
///
/// # Panics
///
/// When `units` are past a counted string's reach, or the buffer past an ANSI_STRING's room: the
/// callers hand names of MAX_PATH.
pub fn unicode_string_to_ansi(out: &mut OutBuf<'_, u8>, units: &[u16]) {
    let source = UnicodeString::from_units(units).expect("a name of MAX_PATH");
    let mut narrow = nt::AnsiString {
        length: 0,
        maximum_length: u16::try_from(out.len()).expect("a buffer of a counted string's room"),
        buffer: out.as_mut_ptr(),
    };
    // SAFETY: ntdll's export, over the string above (kernel32's own units) and into the caller's
    // buffer (the edge value's contract), no more than the ANSI string's room, its length.
    unsafe { nt::RtlUnicodeStringToAnsiString(&raw mut narrow, &raw const source, 0) };
}

/// RtlUnicodeToMultiByteSize: the bytes `units` take narrowed through the ANSI code page.
pub fn unicode_to_multi_byte_size(units: &[u16]) -> usize {
    let mut size = 0u32;
    // SAFETY: ntdll's export, over the units and into the local size.
    unsafe {
        nt::RtlUnicodeToMultiByteSize(&raw mut size, units.as_ptr(), (2 * units.len()) as u32)
    };
    size as usize
}

/// RtlUnicodeToMultiByteN into kernel32's own bytes: `units` narrowed, as many as `out` holds.
pub fn unicode_to_multi_byte_into(out: &mut [u8], units: &[u16]) {
    // SAFETY: ntdll's export, over the units and into the buffer, of the sizes given.
    unsafe {
        nt::RtlUnicodeToMultiByteN(
            out.as_mut_ptr(),
            out.len() as u32,
            core::ptr::null_mut(),
            units.as_ptr(),
            (2 * units.len()) as u32,
        )
    };
}

/// RtlInitAnsiString: the counted string over a caller's NUL-terminated string (the empty one for
/// none), its buffer the caller's.
pub fn init_ansi_string(text: Option<&InStr<'_>>) -> nt::AnsiString {
    let mut ansi = nt::AnsiString::empty();
    // SAFETY: ntdll's export, into the local string and over the caller's string, which it reads
    // to its terminator (the edge's contract), or null.
    unsafe { nt::RtlInitAnsiString(&raw mut ansi, text.map_or(core::ptr::null(), InStr::as_ptr)) };
    ansi
}

/// RtlInitAnsiString, then RtlAnsiStringToUnicodeString into `out`, terminated: a caller's narrow
/// string (the empty one for none) converted through the ANSI code page into kernel32's own
/// buffer; its length in units, or the conversion's status (STATUS_BUFFER_OVERFLOW when the
/// buffer cannot hold it and its terminator).
pub fn ansi_to_unicode(text: Option<&InStr<'_>>, out: &mut [u16]) -> Result<usize, NtStatus> {
    let ansi = init_ansi_string(text);
    let mut wide = crate::base::unicode_string(out, 0);
    // SAFETY: ntdll's export, over the counted caller's string and into the buffer, of the room
    // its counted string gives.
    checked(unsafe { nt::RtlAnsiStringToUnicodeString(&raw mut wide, &raw const ansi, 0) })?;
    Ok(usize::from(wide.length) / 2)
}

/// RtlAnsiStringToUnicodeString's allocating form: a counted narrow string (its buffer a caller's
/// string, read to its length) converted through the ANSI code page onto the process heap; the
/// string (its buffer ntdll's block), or the conversion's status.
pub fn ansi_to_unicode_on_heap(ansi: &nt::AnsiString) -> Result<UnicodeString, NtStatus> {
    let mut wide = UnicodeString::empty();
    // SAFETY: ntdll's export, over the counted string and into the local string, whose buffer it
    // allocates on the process heap.
    checked(unsafe { nt::RtlAnsiStringToUnicodeString(&raw mut wide, ansi, 1) })?;
    Ok(wide)
}

/// RtlUnicodeStringToAnsiString's allocating form: `units` narrowed through the ANSI code page into
/// a new NUL-terminated block on the process heap; the block, none when the heap has no room.
pub fn unicode_to_ansi_on_heap(units: &[u16]) -> Option<NonNull<u8>> {
    let source = UnicodeString::from_units(units)?;
    let mut narrow = nt::AnsiString::empty();
    // SAFETY: ntdll's export, over the string above (kernel32's own units) and into the local
    // string, whose buffer it allocates on the process heap.
    checked(unsafe { nt::RtlUnicodeStringToAnsiString(&raw mut narrow, &raw const source, 1) })
        .ok()?;
    NonNull::new(narrow.buffer)
}

/// RtlUpcaseUnicodeString into kernel32's own buffer: `units` upper-cased into the first
/// `units.len()` units of `out` (ntdll adds no terminator, so what follows them stays); the
/// conversion's status when it fails.
///
/// # Panics
///
/// When `out` is shorter than `units`, or `units` past a counted string's reach: the callers check
/// both.
pub fn upcase_into(units: &[u16], out: &mut [u16]) -> Result<(), NtStatus> {
    let source = UnicodeString::from_units(units).expect("a string within a counted one's reach");
    let mut upper = crate::base::unicode_string(out, 0);
    assert!(
        upper.maximum_length >= source.length,
        "a buffer short of the string"
    );
    // SAFETY: ntdll's export, over the string above (the caller's units) and into kernel32's
    // buffer, no more than its room, which holds the string.
    checked(unsafe { nt::RtlUpcaseUnicodeString(&raw mut upper, &raw const source, 0) })
}

/// RtlUnicodeStringToInteger: the number `units` spell in `base` (0: decimal unless a prefix says
/// otherwise); STATUS_INVALID_PARAMETER for a base ntdll does not read.
///
/// # Panics
///
/// When `units` are past a counted string's reach: the callers check.
pub fn unicode_string_to_integer(units: &[u16], base: u32) -> Result<u32, NtStatus> {
    let text = UnicodeString::from_units(units).expect("a string within a counted one's reach");
    // SAFETY: ntdll's export, over the string above (the caller's units) and into the local.
    written(|value| unsafe { nt::RtlUnicodeStringToInteger(&raw const text, base, value) })
}

/// RtlUnicodeStringToAnsiString into a caller's buffer, its answer kept: `units` narrowed through
/// the ANSI code page over an ANSI_STRING whose room is the buffer's (a counted string's at most):
/// the bytes written before the terminator, or STATUS_BUFFER_OVERFLOW when the string and its
/// terminator do not fit — what fits written then, terminated (nothing for no room).
///
/// # Panics
///
/// When `units` are past a counted string's reach: the callers hand atom names.
pub fn unicode_string_to_ansi_checked(
    out: &mut OutBuf<'_, u8>,
    units: &[u16],
) -> Result<usize, NtStatus> {
    let source = UnicodeString::from_units(units).expect("a name within a counted string's reach");
    let mut narrow = nt::AnsiString {
        length: 0,
        maximum_length: u16::try_from(out.len()).unwrap_or(u16::MAX),
        buffer: out.as_mut_ptr(),
    };
    // SAFETY: ntdll's export, over the string above (kernel32's own units) and into the caller's
    // buffer (the edge value's contract), no more than the ANSI string's room, its length.
    checked(unsafe { nt::RtlUnicodeStringToAnsiString(&raw mut narrow, &raw const source, 0) })?;
    Ok(usize::from(narrow.length))
}
