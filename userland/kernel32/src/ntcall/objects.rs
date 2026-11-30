//! Handles: closing and duplicating them, their flags, and the object directories.

use core::mem::size_of;

use rtl::pod::Pod;

use super::seam::{answered, checked, out_pointer, written, NtStatus};
use crate::edge::Out;
use crate::nt::{self, ObjectAttributes, UnicodeString};

/// RtlNtStatusToDosError: the Win32 error a status maps to (ntdll keeps the status as the thread's
/// last status).
pub fn nt_status_to_dos_error(status: NtStatus) -> u32 {
    // SAFETY: ntdll's export, callable with any status.
    unsafe { nt::RtlNtStatusToDosError(status) }
}

/// NtOpenDirectoryObject: a handle to the object directory the attributes name.
pub fn open_directory_object(access: u32, attributes: &ObjectAttributes) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export, over the attributes (their name a counted string whose buffer holds
    // its length), into the local handle.
    written(|opened| unsafe { nt::NtOpenDirectoryObject(opened, access, attributes) })
}

/// NtQueryDirectoryObject: the directory's entries from `context` on (from the first under
/// `restart`) into `buffer`, one alone under `single`; the context moved past them, the bytes
/// needed into `returned`. The success status (STATUS_MORE_ENTRIES among them).
pub fn query_directory_object(
    handle: u32,
    buffer: &mut [u8],
    single: bool,
    restart: bool,
    context: &mut u32,
    returned: &mut u32,
) -> Result<NtStatus, NtStatus> {
    // SAFETY: ntdll's export, into kernel32's own buffer of the length given, its context and
    // its length.
    answered(unsafe {
        nt::NtQueryDirectoryObject(
            handle,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            u32::from(single),
            u32::from(restart),
            context,
            returned,
        )
    })
}

/// NtOpenSymbolicLinkObject: a handle to the link the attributes name.
pub fn open_symbolic_link_object(
    access: u32,
    attributes: &ObjectAttributes,
) -> Result<u32, NtStatus> {
    // SAFETY: ntdll's export, over the attributes (their name a counted string whose buffer holds
    // its length), into the local handle.
    written(|opened| unsafe { nt::NtOpenSymbolicLinkObject(opened, access, attributes) })
}

/// NtQuerySymbolicLinkObject: the link's target into `target`'s buffer (its Length set), the
/// target's size with its terminator into `returned`.
pub fn query_symbolic_link_object(
    handle: u32,
    target: &mut UnicodeString,
    returned: &mut u32,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, into the string's buffer of its MaximumLength (the caller's string
    // over its own buffer) and the local length.
    checked(unsafe { nt::NtQuerySymbolicLinkObject(handle, target, returned) })
}

/// NtClose: the handle closed (a handle is no memory: closing one kernel32 or its caller still
/// names makes their later calls fail, nothing worse).
pub fn close(handle: u32) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export, over a plain value: the service touches no memory of the process's.
    checked(unsafe { nt::NtClose(handle) })
}

/// NtDuplicateObject: a handle to the source's object made in the target process, the new handle
/// written where asked (none: made and closed again, as the service does with no place for it).
#[allow(clippy::too_many_arguments)]
pub fn duplicate_object(
    source_process: u32,
    source: u32,
    target_process: u32,
    target: Option<&mut Out<'_, u32>>,
    access: u32,
    attributes: u32,
    options: u32,
) -> Result<(), NtStatus> {
    // SAFETY: ntdll's export; the one place it writes is the handle's, the caller's place (which
    // the service probes) or null.
    checked(unsafe {
        nt::NtDuplicateObject(
            source_process,
            source,
            target_process,
            out_pointer(target),
            access,
            attributes,
            options,
        )
    })
}

/// ObjectHandleFlagInformation, NtQueryObject's and NtSetInformationObject's class 4.
const OBJECT_HANDLE_FLAG_INFORMATION: u32 = 4;

/// OBJECT_HANDLE_FLAG_INFORMATION: a handle's inheritance and its protection from close, as
/// BOOLEANs.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HandleFlags {
    pub inherit: u8,
    pub protect_from_close: u8,
}

const _: () = assert!(size_of::<HandleFlags>() == 2);

// SAFETY: integers, without padding.
unsafe impl Pod for HandleFlags {}

/// A handle's flags (NtQueryObject, ObjectHandleFlagInformation).
pub fn handle_flags(handle: u32) -> Result<HandleFlags, NtStatus> {
    let mut flags = HandleFlags::default();
    let out = flags.as_bytes_mut();
    // SAFETY: ntdll's export, into the structure's own bytes; no return length asked.
    checked(unsafe {
        nt::NtQueryObject(
            handle,
            OBJECT_HANDLE_FLAG_INFORMATION,
            out.as_mut_ptr(),
            out.len() as u32,
            core::ptr::null_mut(),
        )
    })?;
    Ok(flags)
}

/// Set a handle's flags (NtSetInformationObject, ObjectHandleFlagInformation).
pub fn set_handle_flags(handle: u32, flags: HandleFlags) -> Result<(), NtStatus> {
    let bytes = flags.as_bytes();
    // SAFETY: ntdll's export, from the structure's own bytes.
    checked(unsafe {
        nt::NtSetInformationObject(
            handle,
            OBJECT_HANDLE_FLAG_INFORMATION,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    })
}
