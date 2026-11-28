//! The registry: a key opened, a value read.

use super::seam::{written, NtStatus};
use crate::nt::{self, ObjectAttributes, UnicodeString};

/// NtOpenKey: the key the attributes name, opened with `access`.
pub fn open_key(access: u32, attributes: &ObjectAttributes) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export: it writes the local handle and reads the attributes and their name.
    written(|key| unsafe { nt::NtOpenKey(key, access, attributes) })
}

/// NtQueryValueKey: `key`'s value `name`, its information of `class` into `information`: the
/// bytes the information takes. STATUS_BUFFER_OVERFLOW is a failure that wrote what fits.
pub fn query_value_key(
    key: u32,
    name: &UnicodeString,
    class: u32,
    information: &mut [u8],
) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export: it reads the name, writes at most the buffer's length into it, and
    // the length into the local.
    written(|length| unsafe {
        nt::NtQueryValueKey(
            key,
            name,
            class,
            information.as_mut_ptr(),
            information.len() as u32,
            length,
        )
    })
}
