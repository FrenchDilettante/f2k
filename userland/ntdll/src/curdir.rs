//! The current directory, where Windows 2000 keeps it: the process parameters' CurrentDirectory (a
//! CURDIR: its DOS path, with its trailing separator, and an open handle to the directory), changed
//! under the PEB lock. RtlSetCurrentDirectory_U opens the new directory (NtOpenFile) before it lets
//! the old one go (NtClose), so a directory that cannot be opened leaves the current one as it was.
//!
//! The DOS paths every Win32 file call takes are made absolute against it here
//! (RtlGetFullPathName_U) and turned into the NT paths the system services take
//! (RtlDosPathNameToNtPathName_U): a relative path under the current directory comes back as a name
//! relative to its handle, which the caller opens through the handle (OBJECT_ATTRIBUTES'
//! RootDirectory), as on Windows 2000.

use rtl::cstr::units_until_nul;
use rtl::edge::{Out, OutBuf};
use rtl::file::{FILE_DIRECTORY_FILE, FILE_SYNCHRONOUS_IO_NONALERT};
use rtl::file::{FILE_SHARE_READ, FILE_SHARE_WRITE};
// NtOpenFile's arguments for a current directory: traverse and synchronize, the share modes
// Windows 2000 opens it with (read and write: the directory cannot be deleted while it is
// current), a directory, synchronous I/O; OBJ_CASE_INSENSITIVE | OBJ_INHERIT.
use rtl::nt::access::{FILE_TRAVERSE, SYNCHRONIZE};
use rtl::nt::info::FileBasicInformation;
use rtl::nt::{OBJ_CASE_INSENSITIVE, OBJ_INHERIT};
use rtl::path::{
    dos_path_to_nt,
    full_path_name,
    nt_path,
    path_type,
    PathError,
    PathType,
    MAX_PATH,
};
use rtl::status::{STATUS_NAME_TOO_LONG, STATUS_OBJECT_NAME_INVALID, STATUS_SUCCESS};
use rtl::string::UnicodeString;
use rtl::sys;
use rtl::text::eq_ignore_case;

use crate::params::{with_own_parameters, OwnParameters};
use crate::service::{self, ObjectAttributes};
use crate::strings::caller_units;

/// The OBJECT_ATTRIBUTES naming `name` (the namespace's root its directory), with `attributes`.
fn attributes(name: &UnicodeString, attributes: u32) -> ObjectAttributes<'_> {
    ObjectAttributes {
        length: core::mem::size_of::<ObjectAttributes>() as u32,
        root_directory: 0,
        object_name: name,
        attributes,
        security_descriptor: 0,
        security_quality_of_service: 0,
    }
}

/// A UNICODE_STRING over `units` (the services only read it).
fn counted(units: &[u16]) -> UnicodeString {
    UnicodeString {
        length: (2 * units.len()) as u16,
        maximum_length: (2 * units.len()) as u16,
        buffer: units.as_ptr().cast_mut(),
    }
}

/// Open the directory at the NT path `name` as a current directory: its handle, or the status.
fn open_directory(name: &[u16]) -> Result<u32, u32> {
    let string = counted(name);
    let attributes = attributes(&string, OBJ_CASE_INSENSITIVE | OBJ_INHERIT);
    service::open_file(
        &attributes,
        FILE_TRAVERSE | SYNCHRONIZE,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
    )
}

/// RtlSetCurrentDirectory_U: `path` made absolute against the current directory, its trailing
/// separator added, opened (NtOpenFile: a missing directory is the open's status, a file
/// STATUS_NOT_A_DIRECTORY), then the current directory: its DOS path and handle (the old handle
/// closed). The current directory itself keeps its open handle: only its path's spelling is taken,
/// nothing is opened or closed — a SetCurrentDirectory to where the process already is leaves its
/// handle table as it was (the files fixture's slots block: the next open takes the slot freed
/// before it). "Itself" is the full path as the caller spelled it, before the trailing separator
/// is added, matching the current directory less its own, in any case: the same directory given
/// with a trailing backslash is reopened (the old handle closed), as on Windows 2000. A drive's
/// root keeps its separator on both sides of the comparison. STATUS_OBJECT_NAME_INVALID for an
/// empty path, STATUS_NAME_TOO_LONG for one past the DOS path's room.
///
/// # Safety
///
/// `path` is a UNICODE_STRING whose buffer holds its length.
#[unsafe(export_name = "f2k_export_RtlSetCurrentDirectory_U")]
pub unsafe extern "system" fn rtl_set_current_directory_u(path: *const UnicodeString) -> u32 {
    // SAFETY: the caller's string (the function's contract).
    let path = unsafe { caller_units(path) };
    with_own_parameters(|own| set_current_directory(own, path))
}

/// RtlSetCurrentDirectory_U's work, over the process's own block under the PEB lock.
fn set_current_directory(own: &mut OwnParameters, path: &[u16]) -> u32 {
    let mut full = [0u16; MAX_PATH + 1];
    let made = full_path_name(path, own.current_path(), &mut full[..MAX_PATH]);
    let mut length = match made {
        Ok((length, _)) => length,
        Err(PathError::Empty) => return STATUS_OBJECT_NAME_INVALID,
        Err(PathError::TooLong) => return STATUS_NAME_TOO_LONG,
    };
    let old = own.current_handle();
    let same = old != 0 && same_directory(&full[..length], own.current_path());
    if full[length - 1] != u16::from(b'\\') {
        full[length] = u16::from(b'\\');
        length += 1;
    }
    // The DOS path's room holds the path and its terminator.
    if !own.current_path_fits(length) {
        return STATUS_NAME_TOO_LONG;
    }
    let handle = if same {
        old
    } else {
        let mut name = [0u16; MAX_PATH + 8];
        let Ok(name_length) = nt_path(&full[..length], &mut name) else {
            return STATUS_NAME_TOO_LONG;
        };
        let handle = match open_directory(&name[..name_length]) {
            Ok(handle) => handle,
            Err(status) => return status,
        };
        if old != 0 {
            service::close(old);
        }
        handle
    };
    own.set_current_directory(&full[..length], handle);
    STATUS_SUCCESS
}

/// Whether `full`, a full path as the caller spelled it (before its trailing separator is added),
/// names the current directory `current` (its DOS path, with its trailing separator): the same
/// units in any case, `current` taken less its separator unless it is a drive's root (`C:\`).
fn same_directory(full: &[u16], current: &[u16]) -> bool {
    let current = match current {
        [rest @ .., last] if current.len() > 3 && *last == u16::from(b'\\') => rest,
        _ => current,
    };
    eq_ignore_case(full, current)
}

/// RtlGetCurrentDirectory_U: the current directory's DOS path into the caller's buffer of
/// `buffer_length` bytes, without its trailing separator (a drive's root keeps it): its length in
/// bytes, or, when it does not fit with its terminator, the bytes it needs (terminator included),
/// nothing written.
///
/// # Safety
///
/// `buffer` holds `buffer_length` bytes.
#[unsafe(export_name = "f2k_export_RtlGetCurrentDirectory_U")]
pub unsafe extern "system" fn rtl_get_current_directory_u(
    buffer_length: u32,
    buffer: *mut u16,
) -> u32 {
    // SAFETY: the caller's buffer of `buffer_length` bytes (the function's contract).
    let mut out = unsafe { OutBuf::new(buffer, buffer_length as usize / 2) };
    with_own_parameters(|own| {
        let units = own.current_path();
        let mut length = units.len();
        if length > 3 && units[length - 1] == u16::from(b'\\') {
            length -= 1;
        }
        if out.len() < length + 1 {
            (2 * (length + 1)) as u32
        } else {
            out.put(&units[..length]);
            out.set(length, 0);
            (2 * length) as u32
        }
    })
}

/// The process's first thread's share of the loader's work: open the starting current directory's
/// handle (the kernel names it in the process parameters; a directory that cannot be opened leaves
/// it without one). Never inlined: its copy of the path stays out of the frame the process's DLLs
/// load under.
#[inline(never)]
pub fn open_starting_directory() {
    let mut copy = [0u16; MAX_PATH + 1];
    with_own_parameters(|own| {
        let units = own.current_path();
        let length = units.len().min(MAX_PATH);
        copy[..length].copy_from_slice(&units[..length]);
        if length != 0 {
            let _ = set_current_directory(own, &copy[..length]);
        }
    });
}

/// RTL_RELATIVE_NAME, Windows 2000's: the name relative to the directory, and the directory's
/// handle.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RelativeName {
    pub name: UnicodeString,
    pub containing_directory: u32,
}

/// The longest string a path call takes, in units: UNICODE_STRING's limit.
const MAX_STRING: usize = 0x7FFF;

/// A NUL-terminated string's units, cut to UNICODE_STRING's limit.
///
/// # Safety
///
/// `string` is aligned for `u16` and points at a NUL-terminated string.
unsafe fn terminated<'a>(string: *const u16) -> &'a [u16] {
    // SAFETY: the caller's contract.
    let units = unsafe { units_until_nul(string) };
    &units[..units.len().min(MAX_STRING)]
}

/// The current directory's DOS path and handle, copied under the PEB lock into `out` (cut to
/// MAX_PATH units and to its room): its length.
pub(crate) fn current_directory(out: &mut [u16]) -> (usize, u32) {
    with_own_parameters(|own| {
        let units = own.current_path();
        let length = units.len().min(MAX_PATH).min(out.len());
        out[..length].copy_from_slice(&units[..length]);
        (length, own.current_handle())
    })
}

/// The NT path's buffer, in units: a full DOS path's room and the longest prefix (`\??\UNC`).
const NT_ROOM: usize = MAX_PATH + 8;

/// The NT path's buffer for `path`, in units: [`NT_ROOM`], or a `\\?\` path's own length and its
/// terminator when longer (it passes untouched, its prefix as long as `\??\`: Windows 2000 sizes
/// its buffer by the path then, so such a path has no MAX_PATH limit), within UNICODE_STRING's.
fn nt_room(path: &[u16]) -> usize {
    match path_type(path) {
        PathType::RootLocalDevice => (path.len() + 1).clamp(NT_ROOM, MAX_STRING),
        _ => NT_ROOM,
    }
}

/// RtlDosPathNameToNtPathName_U: the NT path of a DOS path (see [`rtl::path::dos_path_to_nt`]), in
/// a buffer on the process heap the caller frees (RtlFreeHeap), with its file part, and, when asked
/// and the path is relative and under the current directory, the name relative to the current
/// directory's handle (RTL_RELATIVE_NAME; zeros otherwise). FALSE for an empty path, one whose full
/// form does not fit MAX_PATH (a `\\?\` path's has no such limit: [`nt_room`]), or no room on the
/// heap.
///
/// # Safety
///
/// `dos` is a NUL-terminated string; `nt` points at a UNICODE_STRING; `file_part` and `relative`
/// are null or point at their structures.
#[unsafe(export_name = "f2k_export_RtlDosPathNameToNtPathName_U")]
pub unsafe extern "system" fn rtl_dos_path_name_to_nt_path_name_u(
    dos: *const u16,
    nt: *mut UnicodeString,
    file_part: *mut *mut u16,
    relative: *mut RelativeName,
) -> u32 {
    // SAFETY: the caller's string (the function's contract).
    let path = unsafe { terminated(dos) };
    // SAFETY: the caller's structures (the function's contract).
    let mut nt = unsafe { Out::new(nt) };
    // SAFETY: as above, each optional.
    let mut file_part = unsafe { Out::optional(file_part) };
    // SAFETY: as above.
    let mut relative = unsafe { Out::optional(relative) };
    let mut current = [0u16; MAX_PATH + 1];
    let (current_length, handle) = current_directory(&mut current);
    let heap = sys::process_heap();
    let room = nt_room(path);
    let Some(buffer) = heap.alloc(&sys::Native, 0, 2 * room) else {
        return 0;
    };
    // SAFETY: a fresh block of `room` units.
    let out = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u16, room) };
    let name = match dos_path_to_nt(path, &current[..current_length], handle != 0, out) {
        Ok(name) => name,
        Err(_) => {
            heap.free(&sys::Native, 0, buffer);
            return 0;
        }
    };
    let base = buffer as *mut u16;
    nt.set(UnicodeString {
        length: (2 * name.length) as u16,
        maximum_length: (2 * room) as u16,
        buffer: base,
    });
    if let Some(file_part) = &mut file_part {
        file_part.set(
            name.file_part
                .map_or(core::ptr::null_mut(), |at| base.wrapping_add(at)),
        );
    }
    if let Some(relative) = &mut relative {
        relative.set(match name.relative {
            Some(at) => RelativeName {
                name: UnicodeString {
                    length: (2 * (name.length - at)) as u16,
                    maximum_length: (2 * (name.length - at)) as u16,
                    buffer: base.wrapping_add(at),
                },
                containing_directory: handle,
            },
            None => RelativeName {
                name: UnicodeString {
                    length: 0,
                    maximum_length: 0,
                    buffer: core::ptr::null_mut(),
                },
                containing_directory: 0,
            },
        });
    }
    1
}

/// RtlDoesFileExists_U: whether a DOS path names a file or a directory: its whole NT path (as
/// RtlDosPathNameToNtPathName_U makes it) queried by NtQueryAttributesFile, which must succeed.
/// FALSE for a path no NT path can be made of. kernel32's SearchPath tries its candidates through
/// it.
///
/// # Safety
///
/// `path` is a NUL-terminated string.
#[unsafe(export_name = "f2k_export_RtlDoesFileExists_U")]
pub unsafe extern "system" fn rtl_does_file_exists_u(path: *const u16) -> u32 {
    // SAFETY: the caller's string.
    let path = unsafe { terminated(path) };
    let mut current = [0u16; MAX_PATH + 1];
    let (current_length, _) = current_directory(&mut current);
    let mut name = [0u16; NT_ROOM];
    let Ok(made) = dos_path_to_nt(path, &current[..current_length], false, &mut name) else {
        return 0;
    };
    let string = counted(&name[..made.length]);
    let attributes = attributes(&string, OBJ_CASE_INSENSITIVE);
    let mut basic = FileBasicInformation::default();
    u32::from(service::query_attributes_file(&attributes, &mut basic) == STATUS_SUCCESS)
}

/// RtlDetermineDosPathNameType_U: what a DOS path is ([`rtl::path::path_type`]), as RTL_PATH_TYPE
/// numbers it: 1 `\\server\share`, 2 `C:\name`, 3 `C:name`, 4 `\name`, 5 `name`, 6 `\\.\device`,
/// 7 `\\?\name`.
///
/// # Safety
///
/// `path` is a NUL-terminated string.
#[unsafe(export_name = "f2k_export_RtlDetermineDosPathNameType_U")]
pub unsafe extern "system" fn rtl_determine_dos_path_name_type_u(path: *const u16) -> u32 {
    // SAFETY: the caller's string.
    match path_type(unsafe { terminated(path) }) {
        PathType::UncAbsolute => 1,
        PathType::DriveAbsolute => 2,
        PathType::DriveRelative => 3,
        PathType::Rooted => 4,
        PathType::Relative => 5,
        PathType::LocalDevice => 6,
        PathType::RootLocalDevice => 7,
    }
}

/// RtlGetFullPathName_U: a DOS path made absolute against the current directory and folded (see
/// [`rtl::path::full_path_name`]; no MAX_PATH limit) into the caller's buffer of `buffer_length`
/// bytes: its length in bytes, the file part pointed at (null when it has none); when it does not
/// fit with its terminator, the bytes it needs (terminator included), nothing written; zero for an
/// empty path or no room on the heap.
///
/// # Safety
///
/// `path` is a NUL-terminated string; `buffer` holds `buffer_length` bytes; `file_part` is null or
/// points at a pointer.
#[unsafe(export_name = "f2k_export_RtlGetFullPathName_U")]
pub unsafe extern "system" fn rtl_get_full_path_name_u(
    path: *const u16,
    buffer_length: u32,
    buffer: *mut u16,
    file_part: *mut *mut u16,
) -> u32 {
    // SAFETY: the caller's string (the function's contract).
    let path = unsafe { terminated(path) };
    // SAFETY: the caller's buffer of `buffer_length` bytes (the function's contract).
    let mut out = unsafe { OutBuf::new(buffer, buffer_length as usize / 2) };
    // SAFETY: the caller's pointer, when given (the function's contract).
    let mut file_part = unsafe { Out::optional(file_part) };
    let mut current = [0u16; MAX_PATH + 1];
    let (current_length, _) = current_directory(&mut current);
    // The full path is no longer than the current directory, the path, a prefix and a separator.
    let room = (path.len() + current_length + 8).min(MAX_STRING);
    let heap = sys::process_heap();
    let Some(block) = heap.alloc(&sys::Native, 0, 2 * room) else {
        return 0;
    };
    // SAFETY: a fresh block of `room` units.
    let full = unsafe { core::slice::from_raw_parts_mut(block as *mut u16, room) };
    let answer = match full_path_name(path, &current[..current_length], full) {
        Err(_) => 0,
        Ok((length, _)) if out.len() < length + 1 => (2 * (length + 1)) as u32,
        Ok((length, part)) => {
            out.put(&full[..length + 1]);
            if let Some(file_part) = &mut file_part {
                file_part.set(part.map_or(core::ptr::null_mut(), |at| buffer.wrapping_add(at)));
            }
            (2 * length) as u32
        }
    };
    heap.free(&sys::Native, 0, block);
    answer
}
