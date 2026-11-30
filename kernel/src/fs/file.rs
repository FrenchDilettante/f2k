//! Open files: the file objects behind file handles over the shared records of the files they
//! open, the rights an open is granted, and the read arithmetic over them.
//!
//! The platform's split, three levels deep. A file object (an object-manager kind, see
//! [`crate::ob`]) is one CreateFile: its position, the access it was granted and the sharing it
//! allows, its delete-on-close flag — duplicated handles name the same object and share its
//! position. A file record (NT's FCB) is one file, shared by every open of it: the authoritative
//! copy of its entry (first cluster, size, attributes, times — every write updates it, so no open
//! ever works from a stale copy), its share-access counts, how many opens are still to be cleaned
//! up, and whether a delete is pending. Records are keyed by the entry's identity (its directory
//! and its record there; the root's is its own) and global, not a process's.
//!
//! The share check is NT's IoCheckShareAccess: only opens asking to read, write or delete take
//! part — an open for attributes alone neither checks nor counts — and a new open is refused when
//! it asks for what an existing open does not share, or shares less than an existing open uses.
//! An open's last handle is its cleanup: its share access goes, its delete-on-close marks the file
//! delete-pending, and the last cleanup of a delete-pending file deletes it. While a delete is
//! pending, new opens are refused (STATUS_DELETE_PENDING). The object's last reference releases the
//! record (a mapping can hold an object past its cleanup). A file the system holds open for itself
//! (the paging file: FastFat's FCB_STATE_SYSTEM_FILE) refuses every other open, ahead of the share
//! check (STATUS_ACCESS_DENIED).
//!
//! A directory opens too (backup semantics), for its metadata. Positions are 64-bit, as Win32 file
//! pointers are; files themselves stay within FAT32's 32-bit sizes.
//!
//! An open file's byte-range locks (NT's FILE_LOCK, which FastFat keeps in the file's FCB and
//! FsRtl serves) belong to the file and to their owner: the file object that took them, in the
//! process that took them ([`LockOwner`]). An exclusive lock refuses every other owner's reads and
//! writes in its range, a shared one every write (its owner's too); a new lock is refused where a
//! lock in place overlaps it (an exclusive one, any lock; a shared one, an exclusive lock), its
//! own owner's included. An unlock names a lock exactly. A file object's cleanup releases the locks
//! it holds (FsRtlFastUnlockAll at IRP_MJ_CLEANUP). The locks live in a table of their own beside
//! the records ([`RANGE_LOCKS`] of them across every file), under the records' protection.

#[cfg(test)]
use super::fat32::lookup::File;

mod object;
mod ranges;
mod records;

// What only the target's services name.
#[cfg(target_arch = "x86")]
pub use object::IoState;
pub use object::{Context, FileObject};
pub use ranges::LockError;
#[cfg(target_arch = "x86")]
pub use ranges::LockOwner;
pub use records::FileRecordId;
// The records' type, for the documentation's links to its methods.
#[cfg(doc)]
pub use records::FileRecords;
#[cfg(target_arch = "x86")]
pub use records::{same_entry, with_records, FileRecord, OpenError};

/// How many files can be open at once (across processes): one record per file, whatever its opens.
/// Exhaustion refuses an open of a file not open yet (STATUS_INSUFFICIENT_RESOURCES, FastFat's
/// answer when its pool has no room for the FCB).
pub const FILE_RECORDS: usize = 512;

/// How many byte-range locks can exist at once (across files and processes). Exhaustion is a
/// program-visible failure (the lock is refused: STATUS_INSUFFICIENT_RESOURCES).
pub const RANGE_LOCKS: usize = 256;

/// The access an open asks for, as the share check reads it; the share mode uses the same bits
/// (FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_SHARE_DELETE).
pub const ACCESS_READ: u8 = 1;
pub const ACCESS_WRITE: u8 = 2;
pub const ACCESS_DELETE: u8 = 4;

/// Every share bit.
pub const SHARE_ALL: u8 = ACCESS_READ | ACCESS_WRITE | ACCESS_DELETE;

/// The file access rights (winnt.h), and the generic rights' mapping onto them.
pub mod rights {
    pub use rtl::nt::access::{
        DELETE,
        FILE_ALL_ACCESS,
        FILE_APPEND_DATA,
        FILE_EXECUTE,
        FILE_GENERIC_EXECUTE,
        FILE_GENERIC_READ,
        FILE_GENERIC_WRITE,
        FILE_READ_ATTRIBUTES,
        FILE_READ_DATA,
        FILE_WRITE_ATTRIBUTES,
        FILE_WRITE_DATA,
        GENERIC_ALL,
        GENERIC_EXECUTE,
        GENERIC_READ,
        GENERIC_WRITE,
        MAXIMUM_ALLOWED,
        SYNCHRONIZE,
    };

    /// The specific rights an access mask asks for: the generic rights mapped (the file object's
    /// GENERIC_MAPPING), MAXIMUM_ALLOWED as every right (no security descriptors are kept).
    pub fn mapped(access: u32) -> u32 {
        let mut mapped = access & 0x00FF_FFFF;
        if access & GENERIC_READ != 0 {
            mapped |= FILE_GENERIC_READ;
        }
        if access & GENERIC_WRITE != 0 {
            mapped |= FILE_GENERIC_WRITE;
        }
        if access & GENERIC_EXECUTE != 0 {
            mapped |= FILE_GENERIC_EXECUTE;
        }
        if access & (GENERIC_ALL | MAXIMUM_ALLOWED) != 0 {
            mapped |= FILE_ALL_ACCESS;
        }
        mapped
    }

    /// The share check's view of granted rights (IoCheckShareAccess): reading (read data, execute),
    /// writing (write or append data), deleting.
    pub fn share_access(granted: u32) -> u8 {
        let mut access = 0;
        if granted & (FILE_READ_DATA | FILE_EXECUTE) != 0 {
            access |= super::ACCESS_READ;
        }
        if granted & (FILE_WRITE_DATA | FILE_APPEND_DATA) != 0 {
            access |= super::ACCESS_WRITE;
        }
        if granted & DELETE != 0 {
            access |= super::ACCESS_DELETE;
        }
        access
    }
}

/// How many bytes a read of `count` at `position` moves in a file of `size`: what remains before
/// the end, at most `count`; nothing at or past the end.
pub fn available(position: u64, size: u32, count: u32) -> u32 {
    (size as u64).saturating_sub(position).min(count as u64) as u32
}

/// One open as the file API's readers see it: the file as its record holds it now, with the
/// open's own position, access and sharing (the tests' view of an open).
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OpenFile {
    /// The file, as its record holds it.
    pub file: File,
    /// Where the next read starts; may lie past the end (a read there moves nothing).
    pub position: u64,
    /// The access the open was granted ([`ACCESS_READ`] and kin).
    pub access: u8,
    /// The sharing the open allows others (the same bits).
    pub share: u8,
    /// Whether the file goes when its last open closes (FILE_FLAG_DELETE_ON_CLOSE).
    pub delete_on_close: bool,
}

#[cfg(test)]
impl OpenFile {
    /// A file opened at its start for reading, shared every way.
    #[cfg(test)]
    pub fn new(file: File) -> OpenFile {
        OpenFile {
            file,
            position: 0,
            access: ACCESS_READ,
            share: SHARE_ALL,
            delete_on_close: false,
        }
    }

    /// How many bytes a read of `count` at the position moves (see [`available`]).
    #[cfg(test)]
    pub fn available(&self, count: u32) -> u32 {
        available(self.position, self.file.size, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(size: u32) -> File {
        File::plain(3, size, false)
    }

    /// A read moves what remains before the end, at most the request: all of it, the prefix that
    /// fits, or nothing at the end.
    #[test]
    fn reads_take_what_remains() {
        let mut open = OpenFile::new(file(100));
        assert_eq!(open.available(40), 40);
        open.position = 90;
        assert_eq!(open.available(40), 10, "the prefix before the end");
        open.position = 100;
        assert_eq!(open.available(40), 0, "at the end");
        assert_eq!(OpenFile::new(file(0)).available(4), 0, "an empty file");
    }

    /// The generic rights map onto the file rights, and the share check reads data access alone.
    #[test]
    fn generic_rights_map_onto_file_rights() {
        use rights::*;
        assert_eq!(mapped(GENERIC_READ), 0x0012_0089);
        assert_eq!(mapped(GENERIC_WRITE), 0x0012_0116);
        assert_eq!(mapped(GENERIC_EXECUTE), 0x0012_00A0);
        assert_eq!(mapped(GENERIC_ALL), FILE_ALL_ACCESS);
        assert_eq!(mapped(MAXIMUM_ALLOWED), FILE_ALL_ACCESS);
        assert_eq!(mapped(DELETE | SYNCHRONIZE), DELETE | SYNCHRONIZE);
        assert_eq!(share_access(mapped(GENERIC_READ)), ACCESS_READ);
        assert_eq!(share_access(mapped(GENERIC_WRITE)), ACCESS_WRITE);
        assert_eq!(
            share_access(FILE_EXECUTE | SYNCHRONIZE),
            ACCESS_READ,
            "a current directory's traverse"
        );
        assert_eq!(share_access(DELETE), ACCESS_DELETE);
        assert_eq!(
            share_access(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE),
            0
        );
    }
}
