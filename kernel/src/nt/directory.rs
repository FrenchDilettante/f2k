//! The object directory services: NtCreateDirectoryObject, NtOpenDirectoryObject,
//! NtQueryDirectoryObject, and NtMakeTemporaryObject (an object's permanence, which the
//! directories' own objects are the first to use).
//!
//! A directory is made and opened as every named kind is (the shared create and open of `sync`):
//! its path resolves in the namespace (see [`crate::ob::namespace`]), compared without regard to
//! case (the directory type is a case-insensitive one on Windows 2000). A query lists a
//! directory's names as Windows 2000's does: its hash buckets in order, an entry an
//! OBJECT_DIRECTORY_INFORMATION (the name and its object's type name), the array ended by a zeroed
//! entry and the strings after it ([`plan`]); a context counts the entries returned so far.

use rtl::nt::UnicodeString;

use super::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::status::*;

/// OBJECT_DIRECTORY_INFORMATION, as a 32-bit caller's buffer holds it: the entry's name and its
/// object's type name.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirectoryInformation {
    pub name: UnicodeString<u32>,
    pub type_name: UnicodeString<u32>,
}

// SAFETY: two UNICODE_STRINGs of 32-bit fields, without padding (the size asserted below is
// theirs): every bit pattern is a value.
unsafe impl rtl::pod::Pod for DirectoryInformation {}

/// The structure's size in bytes.
pub const ENTRY_SIZE: u32 = core::mem::size_of::<DirectoryInformation>() as u32;
const _: () = assert!(ENTRY_SIZE == 16);

/// The bytes one entry takes: its structure, and its name's and type name's units, each
/// terminated.
pub fn entry_bytes(name: usize, type_name: usize) -> u32 {
    ENTRY_SIZE + (2 * name + 2) as u32 + (2 * type_name + 2) as u32
}

/// What a query returns, decided from its entries' sizes before anything is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The entries returned.
    pub count: u32,
    /// The bytes the answer takes (ReturnLength): the entries, the terminating one, the strings;
    /// for STATUS_BUFFER_TOO_SMALL, what the one entry asked for would take.
    pub needed: u32,
    pub status: NtStatus,
}

/// The plan for the entries from the context on, each `(name units, type name units)`, into a
/// buffer of `length` bytes, NtQueryDirectoryObject's loop (from memory of Windows 2000's): the
/// terminating entry is counted first; each entry that fits is taken; the first that does not
/// ends the query with STATUS_MORE_ENTRIES (STATUS_BUFFER_TOO_SMALL when one entry alone was
/// asked for, its size counted in); one entry asked for ends it after the first taken
/// (STATUS_SUCCESS, more or not); no entry left is STATUS_NO_MORE_ENTRIES.
pub fn plan(entries: impl IntoIterator<Item = (usize, usize)>, length: u32, single: bool) -> Plan {
    let mut plan = Plan {
        count: 0,
        needed: ENTRY_SIZE,
        status: STATUS_NO_MORE_ENTRIES,
    };
    for (name, type_name) in entries {
        let bytes = entry_bytes(name, type_name);
        if plan.needed.saturating_add(bytes) > length {
            if single {
                plan.needed = plan.needed.saturating_add(bytes);
                plan.status = STATUS_BUFFER_TOO_SMALL;
            } else {
                plan.status = STATUS_MORE_ENTRIES;
            }
            break;
        }
        plan.needed += bytes;
        plan.count += 1;
        plan.status = STATUS_SUCCESS;
        if single {
            break;
        }
    }
    plan
}

/// A counted string at `buffer` of `units` units, terminated (MaximumLength Length + 2).
fn counted(units: usize, buffer: u32) -> UnicodeString<u32> {
    UnicodeString {
        length: (2 * units) as u16,
        maximum_length: (2 * units + 2) as u16,
        buffer,
    }
}

#[cfg(target_arch = "x86")]
mod services {
    use super::super::sync;
    use super::*;
    use crate::nt::object::type_name;
    use crate::ob::{self, ObjectType, MAX_NAME};

    /// NtCreateDirectoryObject(DirectoryHandle, DesiredAccess, ObjectAttributes): a new object
    /// directory, named by its attributes (none: an unnamed one), or under OBJ_OPENIF the
    /// directory of the name already there (see `sync`'s create).
    pub fn create_directory_object(
        call: &mut NtCall,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
    ) -> NtResult {
        sync::create(
            call.passive(),
            slot,
            access,
            attributes,
            ObjectType::Directory,
            |directory| directory.create_directory(),
        )
    }

    /// NtOpenDirectoryObject(DirectoryHandle, DesiredAccess, ObjectAttributes): a handle to the
    /// directory the attributes name (see `sync`'s open): STATUS_OBJECT_NAME_NOT_FOUND for a name
    /// binding nothing, STATUS_OBJECT_TYPE_MISMATCH for one binding another kind.
    pub fn open_directory_object(
        _: &mut NtCall,
        slot: UserPtr<u32>,
        access: u32,
        attributes: UserAddr,
    ) -> NtResult {
        sync::open(slot, access, attributes, ObjectType::Directory)
    }

    /// NtQueryDirectoryObject(DirectoryHandle, Buffer, Length, ReturnSingleEntry, RestartScan,
    /// Context, ReturnLength): the directory's entries from the context on (from the first under
    /// RestartScan) as [`plan`] decides. The buffer, the context and ReturnLength are probed
    /// first, then the handle (DIRECTORY_QUERY). The context moves past the entries returned on a
    /// success status (STATUS_MORE_ENTRIES included); ReturnLength takes the bytes needed
    /// whatever the status.
    ///
    /// The plan is made in one hold of the directory's lock; each entry's strings are then copied
    /// out of a hold of their own (the lock is never held across a user-memory copy). An entry
    /// gone meanwhile ends the answer early, and one grown past the buffer's room is left for the
    /// next call: the answer never runs past the buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn query_directory_object(
        _: &mut NtCall,
        handle: Handle,
        buffer: UserAddr,
        length: u32,
        single: bool,
        restart: bool,
        context: UserPtr<u32>,
        return_length: UserPtr<u32>,
    ) -> NtResult {
        buffer.probe(length)?;
        context.addr().probe(4)?;
        let start = if restart { 0 } else { context.read()? };
        return_length.addr().probe(4)?;
        let directory = sync::object_needing(
            handle.raw(),
            ObjectType::Directory,
            ob::access::DIRECTORY_QUERY,
        )?;
        let id = directory.id();
        let sizes = |directory: &ob::Directory| {
            let entries = directory.entries(id).skip(start as usize);
            plan(
                entries.map(|(name, object)| (name.len(), type_name(object.kind).len())),
                length,
                single,
            )
        };
        let plan = ob::locked(|directory| sizes(directory));
        if !plan.status.is_success() || plan.count == 0 {
            return_length.write_optional(plan.needed)?;
            return if plan.status.is_success() {
                context.write(start)?;
                Ok(plan.status)
            } else {
                Err(plan.status)
            };
        }
        let end = buffer.raw().wrapping_add(length);
        let mut strings = buffer.offset((plan.count + 1) * ENTRY_SIZE);
        let mut written = 0;
        let mut units = [0u16; MAX_NAME + 1];
        while written < plan.count {
            let index = start as usize + written as usize;
            let found = ob::locked(|directory| {
                let (name, object) = directory.entries(id).nth(index)?;
                units[..name.len()].copy_from_slice(name);
                Some((name.len(), object.kind))
            });
            let Some((count, kind)) = found else { break };
            let kind_name = type_name(kind);
            if strings
                .raw()
                .wrapping_add(entry_bytes(count, kind_name.len()) - ENTRY_SIZE)
                > end
            {
                break;
            }
            units[count] = 0;
            let name = counted(count, strings.raw());
            strings.write(&rtl::pod::Pod::as_bytes(&units)[..2 * count + 2])?;
            strings = strings.offset(u32::from(name.maximum_length));
            let mut kind_units = [0u8; 64];
            for (pair, byte) in kind_units
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(kind_name.bytes())
            {
                pair[0] = byte;
            }
            let type_name = counted(kind_name.len(), strings.raw());
            strings.write(&kind_units[..2 * kind_name.len() + 2])?;
            strings = strings.offset(u32::from(type_name.maximum_length));
            let entry = DirectoryInformation { name, type_name };
            buffer
                .offset(written * ENTRY_SIZE)
                .write(rtl::pod::Pod::as_bytes(&entry))?;
            written += 1;
        }
        let terminator = DirectoryInformation::default();
        buffer
            .offset(written * ENTRY_SIZE)
            .write(rtl::pod::Pod::as_bytes(&terminator))?;
        let status = match written {
            0 => STATUS_NO_MORE_ENTRIES,
            written if written < plan.count => STATUS_MORE_ENTRIES,
            _ => plan.status,
        };
        return_length.write_optional(strings.raw().wrapping_sub(buffer.raw()))?;
        if !status.is_success() {
            return Err(status);
        }
        context.write(start + written)?;
        Ok(status)
    }

    /// NtMakeTemporaryObject(Handle): the object the handle names stops being permanent (see
    /// [`ob::Directory::make_temporary`]): its name goes with its last handle again. The handle
    /// needs DELETE: STATUS_INVALID_HANDLE for one naming nothing (a pseudo-handle or a console
    /// handle included), STATUS_ACCESS_DENIED for one without it.
    pub fn make_temporary_object(_: &mut NtCall, handle: Handle) -> NtResult {
        if crate::nt::object::is_console_handle(handle.raw()) {
            return Err(STATUS_INVALID_HANDLE);
        }
        let entry = crate::nt::call::calling_process()
            .lookup_handle(handle.raw())
            .ok_or(STATUS_INVALID_HANDLE)?;
        let id = entry.object_id().ok_or(STATUS_INVALID_HANDLE)?;
        ob::access::check(entry.access, rtl::nt::access::DELETE)?;
        let reference = ob::reference(id).ok_or(STATUS_INVALID_HANDLE)?;
        if let Some(followup) = ob::locked(|directory| directory.make_temporary(id)) {
            ob::finish(followup);
        }
        drop(reference);
        Ok(STATUS_SUCCESS)
    }
}

#[cfg(target_arch = "x86")]
pub use self::services::*;

/// The host builds' stand-ins (see [`unserved`]).
#[cfg(not(target_arch = "x86"))]
mod services {
    use super::*;

    unserved! {
        create_directory_object(UserPtr<u32>, u32, UserAddr);
        open_directory_object(UserPtr<u32>, u32, UserAddr);
        query_directory_object(Handle, UserAddr, u32, bool, bool, UserPtr<u32>, UserPtr<u32>);
        make_temporary_object(Handle);
    }
}

#[cfg(not(target_arch = "x86"))]
pub use self::services::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// One entry's room: the structure, its name's units and its type name's, each terminated.
    #[test]
    fn an_entry_takes_its_strings_room() {
        assert_eq!(ENTRY_SIZE, 16);
        // "BaseNamedObjects", a "Directory".
        assert_eq!(entry_bytes(16, 9), 16 + 34 + 20);
        let string = counted(5, 0x1000);
        assert_eq!(
            (string.length, string.maximum_length, string.buffer),
            (10, 12, 0x1000)
        );
    }

    /// The plan: entries while they fit after the terminating one, STATUS_MORE_ENTRIES at the
    /// first that does not, STATUS_SUCCESS when every one did, STATUS_NO_MORE_ENTRIES for none.
    #[test]
    fn a_query_takes_what_fits() {
        let entries = [(1, 5), (2, 5), (3, 9)];
        let all: u32 = 16 + entries.iter().map(|&(n, t)| entry_bytes(n, t)).sum::<u32>();
        assert_eq!(
            plan(entries, all, false),
            Plan {
                count: 3,
                needed: all,
                status: STATUS_SUCCESS
            }
        );
        assert_eq!(
            plan(entries, all - 1, false),
            Plan {
                count: 2,
                needed: all - entry_bytes(3, 9),
                status: STATUS_MORE_ENTRIES
            }
        );
        assert_eq!(
            plan(entries, 8, false),
            Plan {
                count: 0,
                needed: 16,
                status: STATUS_MORE_ENTRIES
            },
            "nothing fits"
        );
        assert_eq!(
            plan([], 0x1000, false),
            Plan {
                count: 0,
                needed: 16,
                status: STATUS_NO_MORE_ENTRIES
            }
        );
    }

    /// One entry asked for: the first, STATUS_SUCCESS whether more follow or not; one that does
    /// not fit is STATUS_BUFFER_TOO_SMALL with the bytes it needs.
    #[test]
    fn a_single_entry_query() {
        let entries = [(4, 5), (2, 5)];
        let one = 16 + entry_bytes(4, 5);
        assert_eq!(
            plan(entries, 0x1000, true),
            Plan {
                count: 1,
                needed: one,
                status: STATUS_SUCCESS
            }
        );
        assert_eq!(
            plan(entries, one - 1, true),
            Plan {
                count: 0,
                needed: one,
                status: STATUS_BUFFER_TOO_SMALL
            }
        );
        assert_eq!(plan([], 0, true).status, STATUS_NO_MORE_ENTRIES);
    }
}
