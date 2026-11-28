//! The file services: files opened, made, read, written, locked and queried.

use super::seam::{checked, pointer, written, Destination, NtStatus, Source};
use crate::edge::Out;
use crate::nt::{self, IoStatus, ObjectAttributes, UnicodeString};

/// NtQueryInformationFile: the class's value of an open file into `out`, as long as it is.
pub fn query_information_file(file: u32, class: u32, out: &mut [u8]) -> Result<(), NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export: it writes no more than the buffer (its length passed with it) and
    // the local I/O status.
    checked(unsafe {
        nt::NtQueryInformationFile(
            file,
            &raw mut io_status,
            out.as_mut_ptr(),
            out.len() as u32,
            class,
        )
    })
}

/// NtSetInformationFile: the class's value of an open file set from `value`.
pub fn set_information_file(file: u32, class: u32, value: &[u8]) -> Result<(), NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export: it reads the buffer (its length passed with it) and writes the
    // local I/O status.
    checked(unsafe {
        nt::NtSetInformationFile(
            file,
            &raw mut io_status,
            value.as_ptr(),
            value.len() as u32,
            class,
        )
    })
}

/// NtOpenFile: the file or directory the attributes name opened for `access`, sharing `share`,
/// with the create options.
pub fn open_file(
    access: u32,
    attributes: &ObjectAttributes,
    share: u32,
    options: u32,
) -> Result<u32, NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export, over the attributes (their name a counted string whose buffer holds
    // its length), into the local handle and I/O status.
    written(|handle| unsafe {
        nt::NtOpenFile(
            handle,
            access,
            attributes,
            &raw mut io_status,
            share,
            options,
        )
    })
}

/// A file NtCreateFile opened or made: its handle, and what the open did (the I/O status's
/// Information: FILE_OPENED, FILE_CREATED, FILE_OVERWRITTEN and the rest).
pub struct CreatedFile {
    pub handle: u32,
    pub information: u32,
}

/// NtCreateFile: the file or directory the attributes name opened or made as `disposition` asks,
/// for `access`, with `file_attributes` (a new file's), sharing `share`, with the create options;
/// no allocation size, no extended attributes.
pub fn create_file(
    access: u32,
    attributes: &ObjectAttributes,
    file_attributes: u32,
    share: u32,
    disposition: u32,
    options: u32,
) -> Result<CreatedFile, NtStatus> {
    let mut handle = 0;
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export, over the attributes (as `open_file`'s), into the local handle and
    // I/O status; the allocation size and the extended attributes none.
    checked(unsafe {
        nt::NtCreateFile(
            &raw mut handle,
            access,
            attributes,
            &raw mut io_status,
            core::ptr::null(),
            file_attributes,
            share,
            disposition,
            options,
            core::ptr::null(),
            0,
        )
    })?;
    Ok(CreatedFile {
        handle,
        information: io_status.information,
    })
}

/// How a read or write runs: synchronously at the file's position, or started at an offset (an
/// OVERLAPPED's), the event signaled when it completes and the APC context the I/O completion
/// reports (the OVERLAPPED's address, as Windows 2000's ReadFile and WriteFile pass it).
#[derive(Clone, Copy)]
pub enum Transfer<'a> {
    AtPosition,
    Started {
        event: u32,
        context: usize,
        offset: &'a u64,
    },
}

impl Transfer<'_> {
    /// The services' event, APC context and offset.
    pub(super) fn arguments(self) -> (u32, usize, *const u64) {
        match self {
            Transfer::AtPosition => (0, 0, core::ptr::null()),
            Transfer::Started {
                event,
                context,
                offset,
            } => (event, context, offset),
        }
    }
}

/// NtReadFile: the file's bytes into `buffer`, as `transfer` says, the I/O status in `io_status`;
/// the service's status as it answers it (STATUS_PENDING, STATUS_END_OF_FILE, a warning with a
/// count).
pub fn read_file(
    file: u32,
    transfer: Transfer<'_>,
    io_status: &mut Out<'_, IoStatus>,
    buffer: Destination<'_>,
) -> NtStatus {
    let (event, context, offset) = transfer.arguments();
    // SAFETY: ntdll's export: the service probes the destination (its length passed with it) and
    // the I/O status place, writing them as the kernel writes a caller's memory; the offset is a
    // local value or none.
    unsafe {
        nt::NtReadFile(
            file,
            event,
            0,
            context,
            io_status.as_ptr(),
            buffer.address as *mut u8,
            buffer.length as u32,
            offset,
            core::ptr::null(),
        )
    }
}

/// NtWriteFile: `buffer`'s bytes to the file, as `transfer` says, the I/O status in `io_status`;
/// the service's status as it answers it.
pub fn write_file(
    file: u32,
    transfer: Transfer<'_>,
    io_status: &mut Out<'_, IoStatus>,
    buffer: Source<'_>,
) -> NtStatus {
    let (event, context, offset) = transfer.arguments();
    // SAFETY: ntdll's export: the service probes the source (its length passed with it) and the
    // I/O status place, as in `read_file`; the offset is a local value or none.
    unsafe {
        nt::NtWriteFile(
            file,
            event,
            0,
            context,
            io_status.as_ptr(),
            buffer.address as *const u8,
            buffer.length as u32,
            offset,
            core::ptr::null(),
        )
    }
}

/// NtFlushBuffersFile: the file's writes to its volume.
pub fn flush_buffers_file(file: u32) -> Result<(), NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export, into the local I/O status.
    checked(unsafe { nt::NtFlushBuffersFile(file, &raw mut io_status) })
}

/// NtLockFile, as LockFile asks it: an exclusive lock of `length` bytes at `offset`, refused at
/// once where a lock overlaps it (no event, no APC, key 0).
pub fn lock_file(file: u32, offset: u64, length: u64) -> Result<(), NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export, over the locals.
    checked(unsafe {
        nt::NtLockFile(
            file,
            0,
            0,
            0,
            &raw mut io_status,
            &raw const offset,
            &raw const length,
            0,
            1,
            1,
        )
    })
}

/// NtUnlockFile, as UnlockFile asks it: the lock of exactly `length` bytes at `offset` (key 0).
pub fn unlock_file(file: u32, offset: u64, length: u64) -> Result<(), NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export, over the locals.
    checked(unsafe {
        nt::NtUnlockFile(
            file,
            &raw mut io_status,
            &raw const offset,
            &raw const length,
            0,
        )
    })
}

/// NtQueryDirectoryFile, synchronously: the open directory's entries of the class into `out` —
/// the first matching `name` alone for `single` (the search restarted with the name), else as many
/// as fit from where the listing stands.
pub fn query_directory_file(
    directory: u32,
    out: &mut [u8],
    class: u32,
    single: bool,
    name: Option<&UnicodeString>,
) -> Result<(), NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export: it writes no more than the buffer (its length passed with it) and
    // the local I/O status, and reads the name (a counted string whose buffer holds its length).
    checked(unsafe {
        nt::NtQueryDirectoryFile(
            directory,
            0,
            0,
            0,
            &raw mut io_status,
            out.as_mut_ptr(),
            out.len() as u32,
            class,
            u32::from(single),
            pointer(name),
            0,
        )
    })
}

/// NtQueryAttributesFile: the FILE_BASIC_INFORMATION (40 bytes) of the file the attributes name.
pub fn query_attributes_file(attributes: &ObjectAttributes) -> Result<[u8; 40], NtStatus> {
    let mut basic = [0u8; 40];
    // SAFETY: ntdll's export, over the attributes (as `open_file`'s), into the structure above,
    // of the class's size.
    checked(unsafe { nt::NtQueryAttributesFile(attributes, basic.as_mut_ptr()) })?;
    Ok(basic)
}

/// NtQueryFullAttributesFile: the FILE_NETWORK_OPEN_INFORMATION (56 bytes) of the file the
/// attributes name.
pub fn query_full_attributes_file(attributes: &ObjectAttributes) -> Result<[u8; 56], NtStatus> {
    let mut network = [0u8; 56];
    // SAFETY: as in `query_attributes_file`, of this class's size.
    checked(unsafe { nt::NtQueryFullAttributesFile(attributes, network.as_mut_ptr()) })?;
    Ok(network)
}

/// NtQueryVolumeInformationFile: the class's value of an open file's volume into `out`, as long
/// as it is.
pub fn query_volume_information_file(
    file: u32,
    class: u32,
    out: &mut [u8],
) -> Result<(), NtStatus> {
    let mut io_status = IoStatus::default();
    // SAFETY: ntdll's export: it writes no more than the buffer (its length passed with it) and
    // the local I/O status.
    checked(unsafe {
        nt::NtQueryVolumeInformationFile(
            file,
            &raw mut io_status,
            out.as_mut_ptr(),
            out.len() as u32,
            class,
        )
    })
}
