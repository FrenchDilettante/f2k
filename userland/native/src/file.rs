//! The file calls a native program makes, wrapped safely: a file opened by its NT name (NtOpenFile,
//! synchronous), renamed or deleted (NtSetInformationFile's FileRenameInformation and
//! FileDispositionInformation), as smss performs PendingFileRenameOperations.

use core::mem::size_of;

use crate::object::ObjectAttributes;
use crate::sys::{
    checked,
    Handle,
    Status,
    UnicodeString,
    OBJ_CASE_INSENSITIVE,
    STATUS_NAME_TOO_LONG,
};

/// The rights asked: deleting (DELETE, what a rename asks too), reading the attributes, and
/// waiting on the file (SYNCHRONIZE, a synchronous open's).
pub const DELETE: u32 = 0x0001_0000;
pub const FILE_READ_ATTRIBUTES: u32 = 0x0080;
pub const SYNCHRONIZE: u32 = 0x0010_0000;

/// The sharing every open here allows: reading, writing and deleting.
const SHARE_ALL: u32 = 0x7;
/// FILE_SYNCHRONOUS_IO_NONALERT: the open's calls complete before they return.
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;

/// The information classes: FileRenameInformation and FileDispositionInformation.
const RENAME: u32 = 10;
const DISPOSITION: u32 = 13;

/// The longest new name a rename takes, in units.
pub const MAX_NAME: usize = 520;

/// IO_STATUS_BLOCK.
#[repr(C)]
#[derive(Default)]
struct IoStatus {
    status: Status,
    information: u32,
}

/// FILE_RENAME_INFORMATION with room for [`MAX_NAME`] units: ReplaceIfExists (a BOOLEAN, its
/// word's low byte), RootDirectory, FileNameLength, FileName.
#[repr(C)]
struct RenameInformation {
    replace: u32,
    root: u32,
    length: u32,
    name: [u16; MAX_NAME],
}

/// The fixed part of [`RenameInformation`], before its name.
const RENAME_FIXED: usize = 12;

const _: () = assert!(size_of::<RenameInformation>() == RENAME_FIXED + 2 * MAX_NAME);

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    fn NtOpenFile(
        handle: *mut u32,
        access: u32,
        attributes: *const ObjectAttributes,
        io: *mut IoStatus,
        share: u32,
        options: u32,
    ) -> Status;
    fn NtSetInformationFile(
        file: u32,
        io: *mut IoStatus,
        information: *const u8,
        length: u32,
        class: u32,
    ) -> Status;
}

/// NtOpenFile: the file `name` (an NT name, `\??\C:\...`), compared without regard to case, with
/// `access` (SYNCHRONIZE added), every sharing allowed, its calls synchronous.
pub fn open_file(name: &[u16], access: u32) -> Result<Handle, Status> {
    let name = UnicodeString::of(name)?;
    let attributes = ObjectAttributes::new(None, &name, OBJ_CASE_INSENSITIVE);
    let mut io = IoStatus::default();
    let mut raw = 0;
    // SAFETY: the handle's slot and the status block on this frame, the attributes and their name
    // borrowed for the call.
    checked(unsafe {
        NtOpenFile(
            &raw mut raw,
            access | SYNCHRONIZE,
            &raw const attributes,
            &raw mut io,
            SHARE_ALL,
            FILE_SYNCHRONOUS_IO_NONALERT,
        )
    })?;
    Ok(Handle::owned(raw))
}

/// NtSetInformationFile of `class` with `information`'s first `length` bytes.
fn set_information(
    file: &Handle,
    information: *const u8,
    length: usize,
    class: u32,
) -> Result<(), Status> {
    let mut io = IoStatus::default();
    // SAFETY: the caller's structure of at least `length` bytes, borrowed for the call; the status
    // block on this frame.
    checked(unsafe {
        NtSetInformationFile(file.raw(), &raw mut io, information, length as u32, class)
    })
}

/// The file `source` renamed to `target` (both NT names), replacing a file of that name when
/// `replace` (FileRenameInformation).
pub fn rename(source: &[u16], target: &[u16], replace: bool) -> Result<(), Status> {
    let mut information = RenameInformation {
        replace: u32::from(replace),
        root: 0,
        length: 0,
        name: [0; MAX_NAME],
    };
    information
        .name
        .get_mut(..target.len())
        .ok_or(STATUS_NAME_TOO_LONG)?
        .copy_from_slice(target);
    information.length = (2 * target.len()) as u32;
    let file = open_file(source, DELETE)?;
    let length = RENAME_FIXED + 2 * target.len();
    set_information(&file, (&raw const information).cast(), length, RENAME)
}

/// The file `name` (an NT name) deleted (FileDispositionInformation's DeleteFile): it goes at its
/// last handle's close, this one's.
pub fn delete(name: &[u16]) -> Result<(), Status> {
    let file = open_file(name, DELETE)?;
    // FILE_DISPOSITION_INFORMATION: DeleteFile, a BOOLEAN.
    let disposition = 1u8;
    set_information(&file, &raw const disposition, 1, DISPOSITION)
}
