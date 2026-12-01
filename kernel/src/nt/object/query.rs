//! NtQueryObject and NtSetInformationObject: what a handle's object is (its counts, its name,
//! its type's name) and the handle's own flags.

use rtl::nt::{ObjectBasicInformation, UnicodeString};

use super::{CURRENT_PROCESS, CURRENT_THREAD};
use crate::nt::call::{Handle, NtCall, NtResult, UserAddr, UserPtr};
use crate::ob::{Entry, ObjectType};
use crate::status::*;

/// OBJECT_INFORMATION_CLASS: ObjectHandleFlagInformation, the one class NtSetInformationObject
/// takes, and NtQueryObject answers beside ObjectBasicInformation, ObjectNameInformation and
/// ObjectTypeInformation.
pub const OBJECT_HANDLE_FLAG_INFORMATION: u32 = 4;
pub const OBJECT_BASIC_INFORMATION: u32 = 0;
pub const OBJECT_NAME_INFORMATION: u32 = 1;
pub const OBJECT_TYPE_INFORMATION: u32 = 2;

/// PUBLIC_OBJECT_BASIC_INFORMATION's size.
pub const OBJECT_BASIC_INFORMATION_SIZE: u32 =
    core::mem::size_of::<ObjectBasicInformation>() as u32;
const _: () = assert!(OBJECT_BASIC_INFORMATION_SIZE == 56);

// A handle's attributes as ObjectBasicInformation reports them: OBJ_PROTECT_CLOSE and OBJ_INHERIT.
use rtl::nt::{OBJ_INHERIT, OBJ_PROTECT_CLOSE};

/// ObjectBasicInformation for the handle `entry` is, its object's counts (pointer, handle) as they
/// stand: the handle's attributes and access, the counts, and the reserved dwords zero (F2K keeps
/// no pool charges, no creation time).
pub fn basic_information(entry: Entry, (pointers, handles): (u32, u32)) -> ObjectBasicInformation {
    let mut attributes = 0;
    if entry.inherit {
        attributes |= OBJ_INHERIT;
    }
    if entry.protect_from_close {
        attributes |= OBJ_PROTECT_CLOSE;
    }
    ObjectBasicInformation {
        attributes,
        granted_access: entry.access,
        handle_count: handles,
        pointer_count: pointers,
        reserved: [0; 10],
    }
}

/// The longest object name ObjectNameInformation answers, in units: a pipe's with its prefix, or
/// a named object's full name (`\BaseNamedObjects\` and a longest name, with room for a few
/// directories more).
const NAME_UNITS: usize = 512;
const _: () = assert!(NAME_UNITS >= 32 + crate::fs::pipes::MAX_PIPE_NAME);
const _: () = assert!(NAME_UNITS >= 32 + crate::ob::MAX_NAME);

/// The prefix a pipe's name takes: the named-pipe file system's device.
const NAMED_PIPE_PREFIX: &[u8] = b"\\Device\\NamedPipe\\";

/// `prefix` (ASCII) then `name` (UTF-16 units, as the namespace keeps names) into `out`: the units
/// written.
fn name_units(prefix: &[u8], name: &[u16], out: &mut [u16]) -> usize {
    let at = rtl::cstr::ascii_into(&mut out[..prefix.len()], prefix);
    out[at..at + name.len()].copy_from_slice(name);
    at + name.len()
}

/// OBJECT_NAME_INFORMATION's layout for a name of `units` units, the caller's structure at
/// `buffer`: the UNICODE_STRING, and the bytes the whole answer takes — the string, its units and
/// their terminator; a nameless object's string is empty, with no buffer.
pub fn name_information(units: usize, buffer: u32) -> (UnicodeString<u32>, u32) {
    let header = core::mem::size_of::<UnicodeString<u32>>() as u32;
    if units == 0 {
        return (UnicodeString::default(), header);
    }
    let length = (2 * units) as u16;
    let string = UnicodeString {
        length,
        maximum_length: length + 2,
        buffer: buffer.wrapping_add(header),
    };
    (string, header + u32::from(length) + 2)
}

/// PUBLIC_OBJECT_TYPE_INFORMATION (winternl.h), NtQueryObject's ObjectTypeInformation: the type's
/// name, then twenty-two reserved dwords (where the native structure keeps the type's object and
/// handle counts and their peaks, its invalid attributes, generic mapping, valid access and pool
/// use, which F2K keeps no record of per type: they are zero), 96 bytes; the name's characters
/// follow it, terminated.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectTypeInformation {
    pub type_name: UnicodeString<u32>,
    pub reserved: [u32; 22],
}

// SAFETY: a UNICODE_STRING of 32-bit fields and u32s, without padding (the size asserted below is
// their sum): every bit pattern is a value.
unsafe impl rtl::pod::Pod for ObjectTypeInformation {}

const _: () = assert!(core::mem::size_of::<ObjectTypeInformation>() == 96);

/// The name of an object type, as Windows 2000 names its object type objects (a mutex's type is
/// the kernel's mutant).
pub fn type_name(kind: ObjectType) -> &'static str {
    match kind {
        ObjectType::Event => "Event",
        ObjectType::Semaphore => "Semaphore",
        ObjectType::Mutex => "Mutant",
        ObjectType::Timer => "Timer",
        ObjectType::Thread => "Thread",
        ObjectType::Process => "Process",
        ObjectType::Section => "Section",
        ObjectType::File => "File",
        ObjectType::Directory => "Directory",
        ObjectType::WindowStation => "WindowStation",
        ObjectType::Desktop => "Desktop",
        ObjectType::Key => "Key",
        ObjectType::Dc => "Dc",
        ObjectType::Brush => "Brush",
        ObjectType::Pen => "Pen",
        ObjectType::Bitmap => "Bitmap",
        ObjectType::Font => "Font",
        ObjectType::Region => "Region",
        ObjectType::Token => "Token",
        ObjectType::Type => "Type",
        ObjectType::SymbolicLink => "SymbolicLink",
        ObjectType::Device => "Device",
        ObjectType::Driver => "Driver",
        ObjectType::Port => "Port",
        ObjectType::WaitablePort => "WaitablePort",
    }
}

/// ObjectTypeInformation's answer for the type named `name`, the caller's structure at `buffer`:
/// the structure, the name's characters after it (the name information's layout: MaximumLength
/// Length + 2), and the bytes the whole answer takes.
pub fn type_information(name: &str, buffer: u32) -> (ObjectTypeInformation, u32) {
    let header = core::mem::size_of::<ObjectTypeInformation>() as u32;
    let length = 2 * name.len() as u16;
    let information = ObjectTypeInformation {
        type_name: UnicodeString {
            length,
            maximum_length: length + 2,
            buffer: buffer.wrapping_add(header),
        },
        reserved: [0; 22],
    };
    (information, header + u32::from(length) + 2)
}

/// OBJECT_HANDLE_FLAG_INFORMATION: a handle's two attributes, as BOOLEANs.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectHandleFlagInformation {
    pub inherit: u8,
    pub protect_from_close: u8,
}

/// The structure's size in bytes.
pub const OBJECT_HANDLE_FLAG_INFORMATION_SIZE: u32 =
    core::mem::size_of::<ObjectHandleFlagInformation>() as u32;
const _: () = assert!(OBJECT_HANDLE_FLAG_INFORMATION_SIZE == 2);

impl ObjectHandleFlagInformation {
    /// An entry's attributes.
    pub fn of(entry: Entry) -> Self {
        ObjectHandleFlagInformation {
            inherit: u8::from(entry.inherit),
            protect_from_close: u8::from(entry.protect_from_close),
        }
    }

    /// `entry` with these attributes (a BOOLEAN is TRUE when nonzero).
    pub fn applied_to(self, entry: Entry) -> Entry {
        Entry {
            inherit: self.inherit != 0,
            protect_from_close: self.protect_from_close != 0,
            ..entry
        }
    }

    /// The structure's bytes, as the caller's buffer holds them.
    pub fn to_bytes(self) -> [u8; 2] {
        [self.inherit, self.protect_from_close]
    }

    /// The structure, from the caller's bytes.
    pub fn from_bytes(bytes: [u8; 2]) -> Self {
        ObjectHandleFlagInformation {
            inherit: bytes[0],
            protect_from_close: bytes[1],
        }
    }
}

/// What NtQueryObject and NtSetInformationObject do with their length: a query takes any buffer
/// with room for the structure (the bytes past it untouched), a set the structure's size exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlagLength {
    AtLeast,
    Exactly,
}

/// The checks NtQueryObject (past its basic, name and type classes) and NtSetInformationObject make
/// of their class and length before the handle: a class other than ObjectHandleFlagInformation is
/// STATUS_INVALID_INFO_CLASS (the all-types information is not answered, and
/// NtSetInformationObject takes the flags alone), a length the service does not take (see
/// [`FlagLength`]) STATUS_INFO_LENGTH_MISMATCH.
pub fn handle_flag_arguments(class: u32, length: u32, rule: FlagLength) -> Result<(), NtStatus> {
    if class != OBJECT_HANDLE_FLAG_INFORMATION {
        return Err(STATUS_INVALID_INFO_CLASS);
    }
    let taken = match rule {
        FlagLength::AtLeast => length >= OBJECT_HANDLE_FLAG_INFORMATION_SIZE,
        FlagLength::Exactly => length == OBJECT_HANDLE_FLAG_INFORMATION_SIZE,
    };
    if !taken {
        return Err(STATUS_INFO_LENGTH_MISMATCH);
    }
    Ok(())
}

/// The flags NtQueryObject answers for a pseudo-handle, which has no entry to read them from: none
/// set (Windows 2000 answers the current process's pseudo-handle so). None for any other handle.
pub fn pseudo_handle_flags(handle: u32) -> Option<ObjectHandleFlagInformation> {
    matches!(handle, CURRENT_PROCESS | CURRENT_THREAD).then_some(ObjectHandleFlagInformation {
        inherit: 0,
        protect_from_close: 0,
    })
}

/// NtQueryObject(Handle, ObjectInformationClass, ObjectInformation, ObjectInformationLength,
/// ReturnLength): ObjectBasicInformation ([`query_basic`]), ObjectNameInformation
/// ([`query_name`]), ObjectTypeInformation ([`query_type`]), or ObjectHandleFlagInformation: the
/// handle's inheritance and its protection from close, from its entry in the calling process's
/// handle table (kernel32's GetHandleInformation), its size written to ReturnLength when given. The
/// class and length are checked first (see [`handle_flag_arguments`]: a buffer too short still has
/// the size written to ReturnLength, as the service's documentation has it), then the handle: a
/// pseudo-handle answers no flags set ([`pseudo_handle_flags`]), any other handle naming no entry
/// (a console handle has none) is STATUS_INVALID_HANDLE. Only the structure's bytes are written,
/// whatever the buffer's length.
pub fn query_object(
    call: &mut NtCall,
    handle: Handle,
    class: u32,
    information: UserAddr,
    length: u32,
    return_length: UserPtr<u32>,
) -> NtResult {
    match class {
        OBJECT_BASIC_INFORMATION => {
            return query_basic(call, handle, information, length, return_length);
        }
        OBJECT_NAME_INFORMATION => {
            return query_name(call, handle, information, length, return_length);
        }
        OBJECT_TYPE_INFORMATION => {
            return query_type(call, handle, information, length, return_length);
        }
        _ => {}
    }
    if let Err(status) = handle_flag_arguments(class, length, FlagLength::AtLeast) {
        if status == STATUS_INFO_LENGTH_MISMATCH {
            return_length.write_optional(OBJECT_HANDLE_FLAG_INFORMATION_SIZE)?;
        }
        return Err(status);
    }
    let flags = match pseudo_handle_flags(handle.raw()) {
        Some(flags) => flags,
        None => handle_entry_flags(call, handle)?,
    };
    information.write(&flags.to_bytes())?;
    return_length.write_optional(OBJECT_HANDLE_FLAG_INFORMATION_SIZE)?;
    Ok(STATUS_SUCCESS)
}

/// ObjectBasicInformation (see [`basic_information`]) of the handle, into a buffer of at least its
/// 56 bytes (STATUS_INFO_LENGTH_MISMATCH otherwise, the size written to ReturnLength), its size
/// written to ReturnLength when given. The pointer count holds the service's own reference, as
/// Windows 2000's does. A handle naming no entry (a console handle has none) is
/// STATUS_INVALID_HANDLE; a pseudo-handle, which has none either, is not served yet
/// (STATUS_NOT_IMPLEMENTED).
fn query_basic(
    call: &mut NtCall,
    handle: Handle,
    information: UserAddr,
    length: u32,
    return_length: UserPtr<u32>,
) -> NtResult {
    if length < OBJECT_BASIC_INFORMATION_SIZE {
        return_length.write_optional(OBJECT_BASIC_INFORMATION_SIZE)?;
        return Err(STATUS_INFO_LENGTH_MISMATCH);
    }
    let entry = handle_entry(call, handle)?;
    let basic = basic_information(entry, counts_of(entry)?);
    information.write(rtl::pod::Pod::as_bytes(&basic))?;
    return_length.write_optional(OBJECT_BASIC_INFORMATION_SIZE)?;
    Ok(STATUS_SUCCESS)
}

/// ObjectNameInformation of the handle's object: an OBJECT_NAME_INFORMATION (a UNICODE_STRING)
/// with the name's units after it, terminated (the capture: the characters follow the structure,
/// MaximumLength is Length + 2, and ReturnLength the whole). A pipe's end is named under
/// `\Device\NamedPipe\`, a named object (a directory, a type) by its full name from the root
/// (`\BaseNamedObjects\<name>`, `\` for the root: [`crate::ob::Directory::full_name`]); an
/// object without a name answers the empty string. A buffer too short for the answer is
/// STATUS_INFO_LENGTH_MISMATCH, the size it needs written to ReturnLength. A disk file's name,
/// and the window stations', desktops' and keys', are not served yet (STATUS_NOT_IMPLEMENTED),
/// nor a pseudo-handle's; a full name past the room for one is STATUS_NAME_TOO_LONG.
fn query_name(
    call: &mut NtCall,
    handle: Handle,
    information: UserAddr,
    length: u32,
    return_length: UserPtr<u32>,
) -> NtResult {
    let entry = handle_entry(call, handle)?;
    let mut units = [0u16; NAME_UNITS + 1];
    let count = object_name(entry, &mut units[..NAME_UNITS])?;
    let (string, needed) = name_information(count, information.raw());
    if length < needed {
        return_length.write_optional(needed)?;
        return Err(STATUS_INFO_LENGTH_MISMATCH);
    }
    information.cast::<UnicodeString<u32>>().write(string)?;
    if count > 0 {
        let bytes = rtl::pod::Pod::as_bytes(&units);
        let header = core::mem::size_of::<UnicodeString<u32>>() as u32;
        information.offset(header).write(&bytes[..2 * count + 2])?;
    }
    return_length.write_optional(needed)?;
    Ok(STATUS_SUCCESS)
}

/// ObjectTypeInformation of the handle's object (see [`type_information`]): its type's name, a
/// pseudo-handle's too (the current process's or thread's). A buffer too short for the answer is
/// STATUS_INFO_LENGTH_MISMATCH, the size it needs written to ReturnLength; a handle naming no
/// entry is STATUS_INVALID_HANDLE.
fn query_type(
    call: &mut NtCall,
    handle: Handle,
    information: UserAddr,
    length: u32,
    return_length: UserPtr<u32>,
) -> NtResult {
    let kind = match handle.raw() {
        CURRENT_PROCESS => ObjectType::Process,
        CURRENT_THREAD => ObjectType::Thread,
        _ => {
            let entry = handle_entry(call, handle)?;
            entry.object_id().ok_or(STATUS_INVALID_HANDLE)?.kind
        }
    };
    let name = type_name(kind);
    let (answer, needed) = type_information(name, information.raw());
    if length < needed {
        return_length.write_optional(needed)?;
        return Err(STATUS_INFO_LENGTH_MISMATCH);
    }
    information.write(rtl::pod::Pod::as_bytes(&answer))?;
    // The name's characters and their terminator, ASCII all of them.
    let mut units = [0u8; 2 * 16];
    for (pair, byte) in units.as_chunks_mut::<2>().0.iter_mut().zip(name.bytes()) {
        pair[0] = byte;
    }
    let header = core::mem::size_of::<ObjectTypeInformation>() as u32;
    information
        .offset(header)
        .write(&units[..2 * name.len() + 2])?;
    return_length.write_optional(needed)?;
    Ok(STATUS_SUCCESS)
}

/// The entry `handle` names in the calling process's table: STATUS_INVALID_HANDLE for none, and a
/// pseudo-handle's (no entry to read) STATUS_NOT_IMPLEMENTED.
fn handle_entry(call: &mut NtCall, handle: Handle) -> Result<Entry, NtStatus> {
    if pseudo_handle_flags(handle.raw()).is_some() {
        return Err(STATUS_NOT_IMPLEMENTED);
    }
    #[cfg(target_arch = "x86")]
    {
        call.process()
            .lookup_handle(handle.raw())
            .ok_or(STATUS_INVALID_HANDLE)
    }
    #[cfg(not(target_arch = "x86"))]
    {
        let _ = call;
        Err(STATUS_INVALID_HANDLE)
    }
}

/// The (pointer, handle) counts of the object `entry` names, the service's reference among them.
fn counts_of(entry: Entry) -> Result<(u32, u32), NtStatus> {
    let id = entry.object_id().ok_or(STATUS_INVALID_HANDLE)?;
    #[cfg(target_arch = "x86")]
    {
        let reference = crate::ob::reference(id).ok_or(STATUS_INVALID_HANDLE)?;
        let counts = crate::ob::locked(|directory| directory.counts(id));
        drop(reference);
        counts.ok_or(STATUS_INVALID_HANDLE)
    }
    #[cfg(not(target_arch = "x86"))]
    {
        let _ = id;
        Err(STATUS_INVALID_HANDLE)
    }
}

/// The name of the object `entry` names, into `out`: its units (0 for none; see [`query_name`]).
fn object_name(entry: Entry, out: &mut [u16]) -> Result<usize, NtStatus> {
    let id = entry.object_id().ok_or(STATUS_INVALID_HANDLE)?;
    match id.kind {
        ObjectType::WindowStation
        | ObjectType::Desktop
        | ObjectType::Key
        | ObjectType::Dc
        | ObjectType::Brush
        | ObjectType::Pen
        | ObjectType::Bitmap
        | ObjectType::Font
        | ObjectType::Region => Err(STATUS_NOT_IMPLEMENTED),
        #[cfg(target_arch = "x86")]
        ObjectType::File => {
            let reference = crate::ob::reference(id).ok_or(STATUS_INVALID_HANDLE)?;
            let object = crate::ob::file_object(reference);
            match object.context {
                crate::fs::file::Context::Pipe(end) => {
                    let count = name_units(NAMED_PIPE_PREFIX, &[], out);
                    Ok(count + crate::fs::pipes::name_of(end, &mut out[count..]))
                }
                crate::fs::file::Context::Disk(_)
                | crate::fs::file::Context::Null
                | crate::fs::file::Context::Device(_) => Err(STATUS_NOT_IMPLEMENTED),
            }
        }
        #[cfg(target_arch = "x86")]
        _ => {
            crate::ob::locked(|directory| directory.full_name(id, out)).ok_or(STATUS_NAME_TOO_LONG)
        }
        #[cfg(not(target_arch = "x86"))]
        _ => {
            let _ = out;
            Err(STATUS_INVALID_HANDLE)
        }
    }
}

/// The flags of the entry `handle` names in the calling process's handle table;
/// STATUS_INVALID_HANDLE for a handle naming none.
fn handle_entry_flags(
    call: &mut NtCall,
    handle: Handle,
) -> Result<ObjectHandleFlagInformation, NtStatus> {
    #[cfg(target_arch = "x86")]
    {
        call.process()
            .lookup_handle(handle.raw())
            .map(ObjectHandleFlagInformation::of)
            .ok_or(STATUS_INVALID_HANDLE)
    }
    #[cfg(not(target_arch = "x86"))]
    {
        let _ = (call, handle);
        Err(STATUS_INVALID_HANDLE)
    }
}

/// NtSetInformationObject(Handle, ObjectInformationClass, ObjectInformation,
/// ObjectInformationLength): ObjectHandleFlagInformation alone: the handle's entry in the calling
/// process's handle table takes the structure's inheritance (what a child process created with
/// inheritance takes) and protection from close (NtClose refuses it: see [`super::close`]);
/// kernel32's SetHandleInformation. The class and length first (see [`handle_flag_arguments`]: the
/// structure's size exactly), then the caller's structure, then the handle (STATUS_INVALID_HANDLE
/// for one naming no entry).
pub fn set_information_object(
    call: &mut NtCall,
    handle: Handle,
    class: u32,
    information: UserAddr,
    length: u32,
) -> NtResult {
    handle_flag_arguments(class, length, FlagLength::Exactly)?;
    let mut bytes = [0u8; 2];
    information.read(&mut bytes)?;
    let flags = ObjectHandleFlagInformation::from_bytes(bytes);
    #[cfg(target_arch = "x86")]
    {
        if call
            .process()
            .update_handle(handle.raw(), |entry| flags.applied_to(entry))
        {
            Ok(STATUS_SUCCESS)
        } else {
            Err(STATUS_INVALID_HANDLE)
        }
    }
    #[cfg(not(target_arch = "x86"))]
    {
        let _ = (call, handle, flags);
        Err(STATUS_INVALID_HANDLE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nt::object::closable;
    use crate::ob::ObjectId;

    fn event() -> Entry {
        Entry::object(
            ObjectId {
                kind: ObjectType::Event,
                index: 3,
                generation: 1,
            },
            0x1F_0003,
            false,
        )
    }

    /// NtQueryObject and NtSetInformationObject answer ObjectHandleFlagInformation alone, the
    /// class checked before the length: a query into any buffer with room for the structure, a
    /// set from its size exactly (the files fixture's flags block).
    #[test]
    fn handle_flags_are_the_one_class_answered() {
        use FlagLength::{AtLeast, Exactly};
        assert_eq!(handle_flag_arguments(4, 2, AtLeast), Ok(()));
        assert_eq!(handle_flag_arguments(4, 8, AtLeast), Ok(()));
        assert_eq!(
            handle_flag_arguments(4, 1, AtLeast),
            Err(STATUS_INFO_LENGTH_MISMATCH)
        );
        assert_eq!(handle_flag_arguments(4, 2, Exactly), Ok(()));
        for length in [0, 1, 4, 8] {
            assert_eq!(
                handle_flag_arguments(4, length, Exactly),
                Err(STATUS_INFO_LENGTH_MISMATCH),
                "{length}"
            );
        }
        for class in [0, 1, 2, 3, 5] {
            for rule in [AtLeast, Exactly] {
                assert_eq!(
                    handle_flag_arguments(class, 1, rule),
                    Err(STATUS_INVALID_INFO_CLASS)
                );
            }
        }
    }

    /// ObjectBasicInformation: the handle's attributes as OBJ_INHERIT and OBJ_PROTECT_CLOSE (the
    /// capture's 0x2 for an inheritable pipe end, 0x0 otherwise), its access, the counts.
    #[test]
    fn basic_information_reports_the_handle_and_the_counts() {
        let entry = Entry {
            inherit: true,
            access: 0x0012_0189,
            ..event()
        };
        let basic = basic_information(entry, (2, 1));
        assert_eq!(
            (
                basic.attributes,
                basic.granted_access,
                basic.handle_count,
                basic.pointer_count
            ),
            (0x2, 0x0012_0189, 1, 2)
        );
        assert_eq!(basic.reserved, [0; 10]);
        let protected = Entry {
            protect_from_close: true,
            ..event()
        };
        assert_eq!(basic_information(protected, (1, 1)).attributes, 0x1);
    }

    /// ObjectTypeInformation's layout: the 96-byte structure, the name's characters right after it,
    /// MaximumLength Length + 2; every type's name fits the answer's room for one.
    #[test]
    fn type_information_lays_the_name_after_the_structure() {
        let (answer, needed) = type_information("Section", 0x0040_1000);
        assert_eq!(
            (answer.type_name.length, answer.type_name.maximum_length),
            (14, 16)
        );
        assert_eq!(answer.type_name.buffer, 0x0040_1000 + 96);
        assert_eq!(answer.reserved, [0; 22]);
        assert_eq!(needed, 96 + 16);
        assert_eq!(type_name(ObjectType::Mutex), "Mutant");
        for kind in [
            ObjectType::WindowStation,
            ObjectType::Section,
            ObjectType::Key,
            ObjectType::Token,
        ] {
            assert!(type_name(kind).len() < 16);
        }
    }

    /// ObjectNameInformation's layout: the characters right after the structure, MaximumLength
    /// Length + 2, the whole 8 + MaximumLength (the capture's checks); a nameless object's string
    /// empty, with no buffer.
    #[test]
    fn name_information_lays_the_name_after_the_string() {
        let (string, needed) = name_information(46, 0x0040_1000);
        assert_eq!((string.length, string.maximum_length), (92, 94));
        assert_eq!(string.buffer, 0x0040_1008);
        assert_eq!(needed, 8 + 94);
        let (empty, needed) = name_information(0, 0x0040_1000);
        assert_eq!(empty, UnicodeString::default());
        assert_eq!(needed, 8);
        let mut out = [0u16; 64];
        let count = name_units(NAMED_PIPE_PREFIX, &[u16::from(b'x')], &mut out);
        assert_eq!(
            std::string::String::from_utf16_lossy(&out[..count]),
            "\\Device\\NamedPipe\\x"
        );
        // A name comes back as the units it was made with, a lone surrogate too.
        let name = [0x4E8B, 0x4EF6, 0xD800];
        let count = name_units(b"\\x\\", &name, &mut out);
        assert_eq!(
            &out[..count - 3],
            &"\\x\\".encode_utf16().collect::<Vec<_>>()[..]
        );
        assert_eq!(&out[count - 3..count], &name[..]);
    }

    /// The pseudo-handles answer no flags set; any other handle is its entry's.
    #[test]
    fn pseudo_handles_answer_no_flags() {
        for handle in [CURRENT_PROCESS, CURRENT_THREAD] {
            assert_eq!(
                pseudo_handle_flags(handle).map(ObjectHandleFlagInformation::to_bytes),
                Some([0, 0])
            );
        }
        for handle in [0, 4, 0xFFFF_FFFD] {
            assert_eq!(pseudo_handle_flags(handle), None);
        }
    }

    /// An entry's attributes read as two BOOLEANs, and set from them (any nonzero byte TRUE), what
    /// the entry names and its access untouched; a protected entry is not closable.
    #[test]
    fn handle_flags_read_and_set_an_entry() {
        let entry = event();
        assert_eq!(ObjectHandleFlagInformation::of(entry).to_bytes(), [0, 0]);
        let set = ObjectHandleFlagInformation::from_bytes([1, 0x80]).applied_to(entry);
        assert_eq!(
            set,
            Entry {
                inherit: true,
                protect_from_close: true,
                ..entry
            }
        );
        assert_eq!(ObjectHandleFlagInformation::of(set).to_bytes(), [1, 1]);
        assert_eq!(closable(set), Err(STATUS_HANDLE_NOT_CLOSABLE));
        let cleared = ObjectHandleFlagInformation::from_bytes([0, 0]).applied_to(set);
        assert_eq!(cleared, entry);
        assert_eq!(closable(cleared), Ok(()));
    }
}
