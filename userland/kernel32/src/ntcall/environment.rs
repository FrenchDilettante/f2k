//! The environment and the current directory.

use super::seam::{checked, pointer, NtStatus};
use crate::nt::{self, UnicodeString};

/// RtlQueryEnvironmentVariable_U in the process's environment: the variable's value into the
/// string's room; the service's status as it answers it (STATUS_BUFFER_TOO_SMALL with the length
/// needed in the string, STATUS_VARIABLE_NOT_FOUND).
pub fn query_environment_variable(name: &UnicodeString, value: &mut UnicodeString) -> NtStatus {
    // SAFETY: ntdll's export, over the counted strings (their buffers hold their length and
    // room).
    unsafe { nt::RtlQueryEnvironmentVariable_U(core::ptr::null_mut(), name, value) }
}

/// RtlSetEnvironmentVariable in the process's environment: the variable set to the value, or
/// deleted for none; the service's status when it is not zero.
pub fn set_environment_variable(
    name: &UnicodeString,
    value: Option<&UnicodeString>,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over the counted strings (their buffers hold their length).
    match unsafe { nt::RtlSetEnvironmentVariable(core::ptr::null_mut(), name, pointer(value)) } {
        0 => Ok(()),
        status => Err(status),
    }
}

/// RtlExpandEnvironmentStrings_U in the process's environment: the source's references expanded
/// into the destination's room, the bytes the expansion needs (its terminator's too) into
/// `needed`; the service's status as it answers it (STATUS_BUFFER_TOO_SMALL).
pub fn expand_environment_strings(
    source: &UnicodeString,
    destination: &mut UnicodeString,
    needed: &mut u32,
) -> NtStatus {
    // SAFETY: ntdll's export, over the counted strings (their buffers hold their length and room)
    // and the local count.
    unsafe { nt::RtlExpandEnvironmentStrings_U(core::ptr::null_mut(), source, destination, needed) }
}

/// RtlGetCurrentDirectory_U: the current directory into `out`; the bytes it takes (its
/// terminator's left out), or the bytes it needs when `out` cannot hold it.
pub fn current_directory(out: &mut [u16]) -> usize {
    // SAFETY: ntdll's export, into the buffer, of its length in bytes.
    unsafe { nt::RtlGetCurrentDirectory_U((2 * out.len()) as u32, out.as_mut_ptr()) as usize }
}

/// RtlSetCurrentDirectory_U: the directory the path names made current.
pub fn set_current_directory(path: &UnicodeString) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over a counted string whose buffer holds its length.
    checked(unsafe { nt::RtlSetCurrentDirectory_U(path) })
}
