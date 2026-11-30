//! What an OBJECT_ATTRIBUTES names for the file services (a path on the boot volume, a pipe, the
//! null device or a driver's device), and the walk of a path.

use super::super::attributes::{self, Root};
use super::super::call::UserAddr;
use super::name::{self, Absolute, FileName};
use crate::fs::fat32::lookup::{find, root, File, LookupError};
use crate::fs::fat32::volume::Volume;
use crate::fs::file::with_records;
use crate::fs::pipes::PipeName;
use crate::status::*;

/// What an OBJECT_ATTRIBUTES names on the boot volume for the file services: the name, the
/// directory it starts at (none: the volume's root), and whether a handle made for it is
/// inheritable.
pub struct Target {
    pub name: FileName,
    pub start: Option<File>,
    pub inherit: bool,
}

/// What an OBJECT_ATTRIBUTES names, by the device the name is on: a path on the boot volume, or
/// a pipe (and whether a handle made for it is inheritable).
// Made once per call and matched at once, never kept: the variants' sizes do not matter.
#[allow(clippy::large_enum_variant)]
pub enum Named {
    Disk(Target),
    Pipe {
        name: PipeName,
        inherit: bool,
    },
    /// The null device (whether a handle made for it is inheritable).
    Null {
        inherit: bool,
    },
    /// A device a loaded driver made, referenced for the open, and the rest of the name after
    /// its own (see [`crate::dev::io`]).
    Device {
        device: crate::dev::io::Referenced,
        inherit: bool,
    },
}

/// Read the OBJECT_ATTRIBUTES at `attributes` for a file service (see [`named`]), for a
/// service that serves the boot volume's names alone: a pipe's name, or the null device's, is
/// not served yet (STATUS_NOT_IMPLEMENTED).
pub fn target(attributes: UserAddr) -> Result<Target, NtStatus> {
    match named(attributes)? {
        Named::Disk(target) => Ok(target),
        Named::Pipe { .. } | Named::Null { .. } | Named::Device { .. } => {
            Err(STATUS_NOT_IMPLEMENTED)
        }
    }
}

/// Read the OBJECT_ATTRIBUTES at `attributes` for a file service: an absolute name, or one
/// relative to an object directory, looked up in the namespace to its device (see
/// [`name::absolute`]: a path on the boot volume, a pipe's, the null device); a loaded driver's
/// device (the I/O manager's own names, asked first); or a name relative to a directory's file
/// object (ntdll names files under the current directory against its handle).
/// STATUS_OBJECT_NAME_INVALID without a name; a root that is neither is
/// STATUS_OBJECT_TYPE_MISMATCH, a file's (not a directory's, or another device's than the disk)
/// STATUS_INVALID_PARAMETER.
pub fn named(attributes: UserAddr) -> Result<Named, NtStatus> {
    if attributes.is_null() {
        return Err(STATUS_INVALID_PARAMETER);
    }
    let mut name = attributes::Name::new();
    let read = attributes::read(attributes, &mut name)?;
    let (root, inherit) = (read.root, read.inherit());
    let (name, start) = match attributes::root_of(root)? {
        Root::None if name.is_empty() => return Err(STATUS_OBJECT_NAME_INVALID),
        Root::None if is_device(&name) => return device(&name, inherit),
        Root::None => return in_namespace(None, &mut name, inherit),
        Root::Directory(id) => {
            let reference = crate::ob::reference(id).ok_or(STATUS_INVALID_HANDLE)?;
            return in_namespace(Some(reference.id()), &mut name, inherit);
        }
        Root::File(id) => {
            let reference = crate::ob::reference(id).ok_or(STATUS_INVALID_HANDLE)?;
            let object = crate::ob::file_object(reference);
            // A name starts only at a disk directory: another device's object is refused as
            // a file is.
            let record = object.disk().ok_or(STATUS_INVALID_PARAMETER)?;
            let directory = crate::fs::io::file_at(record);
            if !directory.directory {
                return Err(STATUS_INVALID_PARAMETER);
            }
            (name::relative(&name)?, Some(directory))
        }
        Root::Other => return Err(STATUS_OBJECT_TYPE_MISMATCH),
    };
    Ok(Named::Disk(Target {
        name,
        start,
        inherit,
    }))
}

/// A name looked up in the namespace, from the root or from the object directory `start`: what
/// it names on its device. Kept out of [`named`]'s frame, which then holds no slot for the answer.
#[inline(never)]
fn in_namespace(
    start: Option<crate::ob::ObjectId>,
    path: &mut attributes::Name,
    inherit: bool,
) -> Result<Named, NtStatus> {
    Ok(match name::absolute(start, path)? {
        Absolute::Disk(name) => Named::Disk(Target {
            name,
            start: None,
            inherit,
        }),
        Absolute::Pipe(name) => Named::Pipe { name, inherit },
        Absolute::Null => Named::Null { inherit },
    })
}

/// Whether a name is one of the I/O manager's (a loaded driver's device, or a link to one), not
/// the file systems'.
fn is_device(units: &[u16]) -> bool {
    crate::dev::io::is_device_name(units)
}

/// A device's answer: the device referenced for the open (see [`Named::Device`]).
#[inline(never)]
fn device(units: &[u16], inherit: bool) -> Result<Named, NtStatus> {
    match crate::dev::io::reference_device(units) {
        Some(Ok(device)) => Ok(Named::Device { device, inherit }),
        Some(Err(status)) => Err(status),
        None => Err(STATUS_OBJECT_NAME_NOT_FOUND),
    }
}

/// What a walk found: the entry the name names, or the directory its last component would be
/// made in.
pub enum Found {
    Existing(File),
    Missing { parent: File },
}

/// A lookup's failure, as its status.
fn lookup_status(error: LookupError) -> NtStatus {
    match error {
        LookupError::Corrupt => STATUS_FILE_CORRUPT_ERROR,
        LookupError::Device(status) => status,
        LookupError::Invalid => STATUS_OBJECT_NAME_INVALID,
        LookupError::NotFound | LookupError::NotADirectory => STATUS_OBJECT_PATH_NOT_FOUND,
    }
}

/// Walk `name` from `start` (none: the volume's root) on a volume the caller holds: a directory
/// on the way that is missing, or a file, is STATUS_OBJECT_PATH_NOT_FOUND. An open file's entry
/// is its record's (the current copy).
pub fn walk(volume: &mut Volume, start: Option<File>, name: &FileName) -> Result<Found, NtStatus> {
    let mut directory = start.unwrap_or_else(|| root(volume));
    let mut components = name.components().peekable();
    while let Some(component) = components.next() {
        if !directory.directory {
            return Err(STATUS_OBJECT_PATH_NOT_FOUND);
        }
        let listed = find(volume, directory.first_cluster, component).map_err(lookup_status)?;
        let last = components.peek().is_none();
        match listed {
            Some(listed) => directory = File::of(&listed, directory.first_cluster),
            None if last => return Ok(Found::Missing { parent: directory }),
            None => return Err(STATUS_OBJECT_PATH_NOT_FOUND),
        }
    }
    let current = with_records(|records| records.current(directory));
    Ok(Found::Existing(current))
}

/// The boot volume's cluster size in bytes (a file's allocation unit).
pub fn cluster_bytes() -> u32 {
    crate::fs::fat32::volume::with_boot_volume(|volume| volume.layout().sectors_per_cluster * 512)
        .unwrap_or(512)
}
