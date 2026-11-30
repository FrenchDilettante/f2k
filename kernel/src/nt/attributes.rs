//! OBJECT_ATTRIBUTES: what every service that names an object reads — the root directory handle,
//! the name (a UNICODE_STRING) and the attributes — and what the root handle names.
//!
//! A name is absolute (a path from the namespace's root `\`, no root handle), or relative to the
//! object directory a root handle names, as kernel32 names its objects relative to
//! `\BaseNamedObjects` (BaseGetNamedObjectDirectory, NtOpenDirectoryObject) on Windows 2000 (see
//! [`crate::ob::namespace`]); the file services name files relative to a directory's file object
//! ([`root_of`]).

use core::mem::size_of;

use rtl::array_vec::ArrayVec;
use rtl::nt::{ObjectAttributes, UnicodeString};
// OBJECT_ATTRIBUTES' Attributes: OBJ_INHERIT, OBJ_CASE_INSENSITIVE and OBJ_OPENIF.
pub use rtl::nt::{OBJ_CASE_INSENSITIVE, OBJ_INHERIT, OBJ_OPENIF};

use super::call::UserAddr;
use crate::status::*;

/// OBJECT_ATTRIBUTES' size.
const OBJECT_ATTRIBUTES_SIZE: u32 = size_of::<ObjectAttributes<u32>>() as u32;

/// The longest name read, in units.
pub const MAX_NAME: usize = 1024;

/// The storage a name an OBJECT_ATTRIBUTES gives is read into: up to [`MAX_NAME`] units.
///
/// The caller holds it and [`read`]'s answer borrows it, rather than the answer owning it: a name
/// is 2 KiB, and the kernel's unoptimized build gives every copy of a returned value a stack slot
/// of its own (returned by value, a name overflowed NtOpenFile's gate stack).
pub type Name = ArrayVec<u16, MAX_NAME>;

/// An OBJECT_ATTRIBUTES, read: the root directory handle, the name (none for a null ObjectName),
/// the attributes, and the SecurityDescriptor pointer as the caller gave it.
pub struct Attributes<'n> {
    pub root: u32,
    pub name: Option<&'n [u16]>,
    pub attributes: u32,
    /// OBJECT_ATTRIBUTES' SecurityDescriptor: a pointer into the caller's memory, zero when none.
    /// A user-mode caller's is captured at once (see [`read`]). Read by the tests; the create and
    /// open services take the captured descriptor through [`crate::ob::security`] instead.
    #[cfg_attr(not(test), allow(dead_code))]
    pub security_descriptor: u32,
}

impl<'n> Attributes<'n> {
    /// Whether a handle the call makes is inheritable.
    pub fn inherit(&self) -> bool {
        self.attributes & OBJ_INHERIT != 0
    }

    /// Whether the name compares case-insensitively (OBJ_CASE_INSENSITIVE).
    pub fn case_insensitive(&self) -> bool {
        self.attributes & OBJ_CASE_INSENSITIVE != 0
    }

    /// The name's units: none for a null ObjectName, as for an empty name.
    pub fn units(&self) -> &'n [u16] {
        self.name.unwrap_or_default()
    }
}

/// Read the OBJECT_ATTRIBUTES at `at`, its name into `name` (whatever it held before dropped).
/// STATUS_INVALID_PARAMETER for a structure of another size, STATUS_NAME_TOO_LONG past
/// [`MAX_NAME`] units.
///
/// A user-mode caller's SecurityDescriptor (when the structure names one) is captured now —
/// probed and copied out of its memory, self-relative, into the pending descriptor the create
/// or open this read is part of stores on the object it makes (see [`crate::ob::security`]); a
/// capture failure fails the read with its status. A kernel-mode caller's is left as it is.
pub fn read(at: UserAddr, name: &mut Name) -> Result<Attributes<'_>, NtStatus> {
    let header = at.cast::<ObjectAttributes<u32>>().read()?;
    if header.length != OBJECT_ATTRIBUTES_SIZE {
        return Err(STATUS_INVALID_PARAMETER);
    }
    name.clear();
    let string = UserAddr(header.object_name);
    let named = !string.is_null();
    if named {
        let string = string.cast::<UnicodeString<u32>>().read()?;
        let units = name
            .try_extend_default(usize::from(string.length) / 2)
            .map_err(|_| STATUS_NAME_TOO_LONG)?;
        UserAddr(string.buffer).read_units(units)?;
    }
    // The security descriptor the caller passed, captured for the create or open to come: the
    // pending slot is cleared first, so a read that captures nothing leaves none behind.
    let security_descriptor = header.security_descriptor;
    crate::ob::security::set_pending(None);
    if security_descriptor != 0
        && crate::ob::security::caller_mode() == crate::sec::CallerMode::User
    {
        if let Some(captured) = crate::ob::security::capture_sd(security_descriptor, true)? {
            crate::ob::security::set_pending(Some(captured));
        }
    }
    Ok(Attributes {
        root: header.root_directory,
        name: named.then_some(name.as_slice()),
        attributes: header.attributes,
        security_descriptor,
    })
}

/// What an OBJECT_ATTRIBUTES' RootDirectory handle names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Root {
    /// No root: the name is absolute.
    None,
    /// An object directory.
    #[cfg(target_arch = "x86")]
    Directory(crate::ob::ObjectId),
    /// A file object (a directory's, for a name relative to it).
    #[cfg(target_arch = "x86")]
    File(crate::ob::ObjectId),
    /// Any other object.
    Other,
}

/// What `handle` names in the calling process, as a root directory: an object directory, the
/// file object of a directory the file services name relative to (ntdll's names under the
/// current directory, see `nt::file::name`); STATUS_INVALID_HANDLE for a handle naming nothing (a
/// console handle included). No access is asked of the handle (ObpLookupObjectName references
/// its root with none).
#[cfg(target_arch = "x86")]
pub fn root_of(handle: u32) -> Result<Root, NtStatus> {
    if handle == 0 {
        return Ok(Root::None);
    }
    if crate::nt::object::is_console_handle(handle) {
        return Err(STATUS_INVALID_HANDLE);
    }
    let entry = super::call::calling_process()
        .lookup_handle(handle)
        .ok_or(STATUS_INVALID_HANDLE)?;
    Ok(match entry.object_id() {
        Some(id) if id.kind == crate::ob::ObjectType::Directory => Root::Directory(id),
        Some(id) if id.kind == crate::ob::ObjectType::File => Root::File(id),
        _ => Root::Other,
    })
}

/// Host builds have no handle table: a root names no object directory.
#[cfg(not(target_arch = "x86"))]
pub fn root_of(handle: u32) -> Result<Root, NtStatus> {
    let _ = STATUS_INVALID_HANDLE;
    Ok(if handle == 0 { Root::None } else { Root::Other })
}

/// The object directory `handle` names in the calling process, referenced for the caller's
/// scope; none for no handle. STATUS_OBJECT_TYPE_MISMATCH for a handle to any other object (a
/// file's included: only the file services name relative to one), STATUS_INVALID_HANDLE for one
/// naming nothing.
#[cfg(target_arch = "x86")]
pub fn root_directory(handle: u32) -> Result<Option<crate::ob::ObRef>, NtStatus> {
    match root_of(handle)? {
        Root::None => Ok(None),
        Root::Directory(id) => crate::ob::reference(id)
            .map(Some)
            .ok_or(STATUS_INVALID_HANDLE),
        Root::File(_) | Root::Other => Err(STATUS_OBJECT_TYPE_MISMATCH),
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;

    /// An OBJECT_ATTRIBUTES reads whole, its name (a UNICODE_STRING) with it: a structure of
    /// another length is refused, a name past the longest is too long, a null name is none.
    #[test]
    fn attributes_read_with_their_name() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use rtl::pod::Pod;

        use crate::user::syscall::host::{install, Page};
        const BASE: u32 = 0x10000;
        // The attributes at BASE, their UNICODE_STRING at +0x20, its units at +0x40.
        let mut page = std::vec![0u8; 0x1000];
        let attributes = ObjectAttributes::<u32> {
            length: 24,
            root_directory: 0x10,
            object_name: BASE + 0x20,
            attributes: OBJ_INHERIT | OBJ_OPENIF,
            security_descriptor: 0,
            security_quality_of_service: 0,
        };
        page[..24].copy_from_slice(attributes.as_bytes());
        let string = UnicodeString::<u32> {
            length: 6,
            maximum_length: 8,
            buffer: BASE + 0x40,
        };
        page[0x20..0x28].copy_from_slice(string.as_bytes());
        page[0x40..0x46].copy_from_slice(b"E\0v\0t\0");
        let memory = Rc::new(RefCell::new(Page::read_only(BASE, page)));
        let _installed = install(memory.clone());

        let mut name = Name::new();
        let got = read(UserAddr(BASE), &mut name).unwrap();
        assert_eq!(got.root, 0x10);
        assert!(got.inherit() && got.attributes & OBJ_OPENIF != 0);
        assert_eq!(got.name, Some(&wide("Evt")[..]));
        assert_eq!(got.units(), &wide("Evt")[..]);

        // Too long: one unit past the longest.
        let long = (2 * (MAX_NAME + 1)) as u16;
        memory.borrow_mut().bytes[0x20..0x22].copy_from_slice(&long.to_le_bytes());
        assert_eq!(
            read(UserAddr(BASE), &mut name).map(|got| got.name),
            Err(STATUS_NAME_TOO_LONG)
        );
        // No name.
        memory.borrow_mut().bytes[8..12].fill(0);
        assert_eq!(
            read(UserAddr(BASE), &mut name).map(|got| got.name),
            Ok(None)
        );
        // Another structure's length.
        memory.borrow_mut().bytes[0] = 28;
        assert_eq!(
            read(UserAddr(BASE), &mut name).map(|got| got.name),
            Err(STATUS_INVALID_PARAMETER)
        );
        assert_eq!(
            read(UserAddr(BASE + 0xFF8), &mut name).map(|got| got.name),
            Err(STATUS_ACCESS_VIOLATION)
        );
    }

    /// The SecurityDescriptor pointer reads as the caller gave it: zero when none, the pointer
    /// when given (a host build serves no user caller, so nothing is captured from it).
    #[test]
    fn attributes_read_their_security_descriptor_pointer() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use rtl::pod::Pod;

        use crate::user::syscall::host::{install, Page};
        const BASE: u32 = 0x20000;
        let mut page = std::vec![0u8; 0x100];
        let attributes = ObjectAttributes::<u32> {
            length: 24,
            root_directory: 0,
            object_name: 0,
            attributes: 0,
            security_descriptor: 0x5000,
            security_quality_of_service: 0,
        };
        page[..24].copy_from_slice(attributes.as_bytes());
        let memory = Rc::new(RefCell::new(Page::read_only(BASE, page)));
        let _installed = install(memory);
        let mut name = Name::new();
        let got = read(UserAddr(BASE), &mut name).unwrap();
        assert_eq!(got.security_descriptor, 0x5000);
        assert_eq!(got.name, None);
        // None given: zero.
        let page = std::vec![0u8; 0x100];
        let attributes = ObjectAttributes::<u32> {
            length: 24,
            root_directory: 0,
            object_name: 0,
            attributes: 0,
            security_descriptor: 0,
            security_quality_of_service: 0,
        };
        let mut page = page;
        page[..24].copy_from_slice(attributes.as_bytes());
        let memory = Rc::new(RefCell::new(Page::read_only(BASE, page)));
        let _installed = install(memory);
        let got = read(UserAddr(BASE), &mut name).unwrap();
        assert_eq!(got.security_descriptor, 0);
    }
}
