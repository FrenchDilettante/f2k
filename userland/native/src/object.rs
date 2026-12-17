//! The object namespace's calls a native program makes, wrapped safely: object directories and
//! symbolic links made, opened and read (NtCreateDirectoryObject, NtOpenDirectoryObject,
//! NtQueryDirectoryObject, NtCreateSymbolicLinkObject, NtOpenSymbolicLinkObject,
//! NtQuerySymbolicLinkObject), and a permanent object made temporary (NtMakeTemporaryObject), as
//! smss makes `\??`'s links and its object directories. Names are counted strings over the caller's
//! units, from the root or from a directory handle; OBJECT_ATTRIBUTES are built here.

use core::marker::PhantomData;
use core::mem::size_of;

use crate::sys::{checked, Handle, Status, UnicodeString, STATUS_SUCCESS};
use crate::text::{units_of, WideBuf};

/// OBJ_PERMANENT: the object outlives its last handle (SeCreatePermanentPrivilege's).
pub const OBJ_PERMANENT: u32 = 0x10;
/// OBJ_OPENIF: a create of a name already bound to an object of the type opens that object.
pub const OBJ_OPENIF: u32 = 0x80;

/// The rights asked: a directory's (DIRECTORY_ALL_ACCESS) or its listing's (DIRECTORY_QUERY and
/// DIRECTORY_TRAVERSE); a link's (SYMBOLIC_LINK_ALL_ACCESS) or its reading's
/// (SYMBOLIC_LINK_QUERY).
pub const DIRECTORY_ALL_ACCESS: u32 = 0x000F_000F;
pub const DIRECTORY_QUERY: u32 = 0x0003;
pub const SYMBOLIC_LINK_ALL_ACCESS: u32 = 0x000F_0001;
pub const SYMBOLIC_LINK_QUERY: u32 = 0x0001;

/// STATUS_OBJECT_NAME_EXISTS: a create under OBJ_OPENIF opened what the name bound.
pub const STATUS_OBJECT_NAME_EXISTS: Status = 0x4000_0000;
/// STATUS_NO_MORE_ENTRIES: a listing's end.
pub const STATUS_NO_MORE_ENTRIES: Status = 0x8000_001A;

/// OBJECT_ATTRIBUTES (24 bytes): a name, from the root or from a directory, its flags, and a
/// security descriptor (none unless a create asks one).
#[repr(C)]
pub(crate) struct ObjectAttributes<'a> {
    length: u32,
    root: u32,
    name: *const UnicodeString<'a>,
    attributes: u32,
    descriptor: u32,
    quality_of_service: u32,
    borrow: PhantomData<&'a UnicodeString<'a>>,
}

const _: () = assert!(size_of::<ObjectAttributes>() == 24);

impl<'a> ObjectAttributes<'a> {
    /// `name`, from `root` (none: the namespace's root), with `attributes`.
    pub(crate) fn new(
        root: Option<&'a Handle>,
        name: &'a UnicodeString<'a>,
        attributes: u32,
    ) -> Self {
        Self {
            length: size_of::<Self>() as u32,
            root: root.map_or(0, Handle::raw),
            name,
            attributes,
            descriptor: 0,
            quality_of_service: 0,
            borrow: PhantomData,
        }
    }

    /// `name`, from `root`, with `attributes` and the security descriptor at `descriptor` (a
    /// pointer into the caller's memory, which the create captures onto the object it makes).
    pub(crate) fn with_descriptor(
        root: Option<&'a Handle>,
        name: &'a UnicodeString<'a>,
        attributes: u32,
        descriptor: *const u8,
    ) -> Self {
        Self {
            length: size_of::<Self>() as u32,
            root: root.map_or(0, Handle::raw),
            name,
            attributes,
            descriptor: descriptor as u32,
            quality_of_service: 0,
            borrow: PhantomData,
        }
    }

    /// No name: an unnamed object's attributes (ObjectName null).
    pub(crate) fn unnamed() -> Self {
        Self {
            length: size_of::<Self>() as u32,
            root: 0,
            name: core::ptr::null(),
            attributes: 0,
            descriptor: 0,
            quality_of_service: 0,
            borrow: PhantomData,
        }
    }
}

#[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
unsafe extern "system" {
    fn NtCreateDirectoryObject(
        handle: *mut u32,
        access: u32,
        attributes: *const ObjectAttributes,
    ) -> Status;
    fn NtOpenDirectoryObject(
        handle: *mut u32,
        access: u32,
        attributes: *const ObjectAttributes,
    ) -> Status;
    fn NtQueryDirectoryObject(
        directory: u32,
        buffer: *mut u8,
        length: u32,
        single: u8,
        restart: u8,
        context: *mut u32,
        returned: *mut u32,
    ) -> Status;
    fn NtCreateSymbolicLinkObject(
        handle: *mut u32,
        access: u32,
        attributes: *const ObjectAttributes,
        target: *const UnicodeString,
    ) -> Status;
    fn NtOpenSymbolicLinkObject(
        handle: *mut u32,
        access: u32,
        attributes: *const ObjectAttributes,
    ) -> Status;
    fn NtQuerySymbolicLinkObject(
        link: u32,
        target: *mut TargetString,
        returned: *mut u32,
    ) -> Status;
    fn NtMakeTemporaryObject(handle: u32) -> Status;
}

/// What a create made: the handle, and whether the name bound an object already (OBJ_OPENIF's
/// STATUS_OBJECT_NAME_EXISTS: the handle is that object's).
#[derive(Debug)]
pub struct Created {
    pub handle: Handle,
    pub existed: bool,
}

/// A create's status, its handle owned: a success, or STATUS_OBJECT_NAME_EXISTS.
fn created(status: Status, raw: u32) -> Result<Created, Status> {
    match status {
        STATUS_SUCCESS | STATUS_OBJECT_NAME_EXISTS => Ok(Created {
            handle: Handle::owned(raw),
            existed: status == STATUS_OBJECT_NAME_EXISTS,
        }),
        status => Err(status),
    }
}

/// NtCreateDirectoryObject: the directory `name` (from `root`, none: the root), with `attributes`
/// (OBJ_CASE_INSENSITIVE, OBJ_PERMANENT, OBJ_OPENIF), all of a directory's rights.
pub fn create_directory(
    root: Option<&Handle>,
    name: &[u16],
    attributes: u32,
) -> Result<Created, Status> {
    let name = UnicodeString::of(name)?;
    let attributes = ObjectAttributes::new(root, &name, attributes);
    let mut raw = 0;
    // SAFETY: the handle's slot on this frame, the attributes and their name borrowed for the call.
    let status = unsafe {
        NtCreateDirectoryObject(&raw mut raw, DIRECTORY_ALL_ACCESS, &raw const attributes)
    };
    created(status, raw)
}

/// NtOpenDirectoryObject: the directory `name` (from `root`) with `access`, compared without regard
/// to case.
pub fn open_directory(root: Option<&Handle>, name: &[u16], access: u32) -> Result<Handle, Status> {
    let name = UnicodeString::of(name)?;
    let attributes = ObjectAttributes::new(root, &name, crate::sys::OBJ_CASE_INSENSITIVE);
    let mut raw = 0;
    // SAFETY: as create_directory's.
    checked(unsafe { NtOpenDirectoryObject(&raw mut raw, access, &raw const attributes) })?;
    Ok(Handle::owned(raw))
}

/// NtCreateSymbolicLinkObject: the link `name` (from `root`) to `target`, with `attributes`, all of
/// a link's rights.
pub fn create_link(
    root: Option<&Handle>,
    name: &[u16],
    target: &[u16],
    attributes: u32,
) -> Result<Created, Status> {
    let name = UnicodeString::of(name)?;
    let target = UnicodeString::of(target)?;
    let attributes = ObjectAttributes::new(root, &name, attributes);
    let mut raw = 0;
    // SAFETY: as create_directory's, the target's string borrowed for the call too.
    let status = unsafe {
        NtCreateSymbolicLinkObject(
            &raw mut raw,
            SYMBOLIC_LINK_ALL_ACCESS,
            &raw const attributes,
            &raw const target,
        )
    };
    created(status, raw)
}

/// NtOpenSymbolicLinkObject: the link `name` itself (from `root`) with `access`, compared without
/// regard to case.
pub fn open_link(root: Option<&Handle>, name: &[u16], access: u32) -> Result<Handle, Status> {
    let name = UnicodeString::of(name)?;
    let attributes = ObjectAttributes::new(root, &name, crate::sys::OBJ_CASE_INSENSITIVE);
    let mut raw = 0;
    // SAFETY: as create_directory's.
    checked(unsafe { NtOpenSymbolicLinkObject(&raw mut raw, access, &raw const attributes) })?;
    Ok(Handle::owned(raw))
}

/// The UNICODE_STRING NtQuerySymbolicLinkObject fills: its Length set, its buffer written.
#[repr(C)]
struct TargetString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

/// The most units a link's target takes here.
pub const MAX_TARGET: usize = 512;

/// NtQuerySymbolicLinkObject: the target of the link `link` names (opened with
/// SYMBOLIC_LINK_QUERY).
pub fn link_target(link: &Handle) -> Result<WideBuf<MAX_TARGET>, Status> {
    let mut units = [0u16; MAX_TARGET];
    let mut string = TargetString {
        length: 0,
        maximum_length: (2 * MAX_TARGET) as u16,
        buffer: units.as_mut_ptr(),
    };
    // SAFETY: the string's buffer is `units`, of its MaximumLength, on this frame; no returned
    // length asked.
    checked(unsafe {
        NtQuerySymbolicLinkObject(link.raw(), &raw mut string, core::ptr::null_mut())
    })?;
    let length = (usize::from(string.length) / 2).min(MAX_TARGET);
    let mut target = WideBuf::new();
    let _ = target.push_units(&units[..length]);
    Ok(target)
}

/// NtMakeTemporaryObject: the permanent object `handle` names (opened with DELETE) goes with its
/// last handle again.
pub fn make_temporary(handle: &Handle) -> Result<(), Status> {
    // SAFETY: a handle of the program's own.
    checked(unsafe { NtMakeTemporaryObject(handle.raw()) })
}

/// One entry of a directory's listing: its name and its type's name.
pub struct Entry {
    pub name: WideBuf<128>,
    pub type_name: WideBuf<32>,
}

/// A listing's room: one OBJECT_DIRECTORY_INFORMATION, its terminating empty one and the strings.
#[repr(C, align(4))]
struct Listing([u8; 1024]);

/// NtQueryDirectoryObject, one entry at a time (ReturnSingleEntry): the entry after `context`
/// (the first under `restart`), `context` moved past it; none at the listing's end.
pub fn directory_entry(
    directory: &Handle,
    context: &mut u32,
    restart: bool,
) -> Result<Option<Entry>, Status> {
    let mut listing = Listing([0; 1024]);
    let base = listing.0.as_ptr() as usize;
    // SAFETY: the listing's bytes on this frame, of their length; the context on the caller's
    // frame; no returned length asked.
    let status = unsafe {
        NtQueryDirectoryObject(
            directory.raw(),
            listing.0.as_mut_ptr(),
            listing.0.len() as u32,
            1,
            u8::from(restart),
            context,
            core::ptr::null_mut(),
        )
    };
    match status {
        STATUS_NO_MORE_ENTRIES => return Ok(None),
        STATUS_SUCCESS => {}
        status => return Err(status),
    }
    let name = listed_string(&listing.0, base, 0).ok_or(STATUS_NO_MORE_ENTRIES)?;
    let type_name = listed_string(&listing.0, base, 8).ok_or(STATUS_NO_MORE_ENTRIES)?;
    Ok(Some(Entry { name, type_name }))
}

/// The UNICODE_STRING at `at` in a listing at address `base`: its units, which the listing holds
/// (none when its buffer points outside it, or they do not fit).
fn listed_string<const N: usize>(listing: &[u8], base: usize, at: usize) -> Option<WideBuf<N>> {
    let word = |at: usize| {
        listing
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let length = (word(at)? & 0xFFFF) as usize;
    let offset = (word(at + 4)? as usize).checked_sub(base)?;
    let bytes = listing.get(offset..offset + length)?;
    let mut units = [0u16; N];
    let units = units_of(bytes, &mut units).ok()?;
    WideBuf::from_units(units).ok()
}
