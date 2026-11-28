//! The DOS paths: made full, made NT paths, tested and typed.

use crate::heap::HeapString;
use crate::nt::{self, RelativeName, UnicodeString};

/// RtlGetFullPathName_U: a path made full against the current directory, into `out`; its length
/// in units when it fits with its terminator, none otherwise (or for a path ntdll cannot make).
pub fn full_path_name(path: &[u16], out: &mut [u16]) -> Option<usize> {
    debug_assert_eq!(path.last(), Some(&0), "the path is NUL-terminated");
    let mut part = core::ptr::null_mut();
    // SAFETY: ntdll's export, over the terminated path and into the buffer of its size.
    let bytes = unsafe {
        nt::RtlGetFullPathName_U(
            path.as_ptr(),
            (2 * out.len()) as u32,
            out.as_mut_ptr(),
            &raw mut part,
        )
    } as usize;
    (bytes != 0 && bytes < 2 * out.len()).then_some(bytes / 2)
}

/// A DOS path's NT form as RtlDosPathNameToNtPathName_U makes it: the whole NT path (its buffer
/// ntdll's block on the process heap), the name relative to the current directory's handle when
/// ntdll made one (its buffer inside the whole path's), and where the last component starts in
/// the whole path, in units (none when it ends in a separator).
pub struct NtPathName {
    pub full: HeapString,
    pub relative: RelativeName,
    pub file_part: Option<usize>,
}

/// The address `at` a service handed back as a place in the units at address `units`, in units
/// from their start (none for null).
fn place_in(units: usize, at: usize) -> Option<usize> {
    (at != 0).then(|| at.wrapping_sub(units) / 2)
}

/// RtlDosPathNameToNtPathName_U: the NT path of a NUL-terminated DOS path; none when ntdll cannot
/// make it.
pub fn dos_path_name_to_nt_path_name(dos: &[u16]) -> Option<NtPathName> {
    assert_eq!(dos.last(), Some(&0), "a DOS path is NUL-terminated");
    let mut full = UnicodeString::empty();
    let mut file_part = core::ptr::null_mut();
    let mut relative = RelativeName {
        name: UnicodeString::empty(),
        containing_directory: 0,
    };
    // SAFETY: ntdll's export, over the terminated path, into the local strings and place.
    let made = unsafe {
        nt::RtlDosPathNameToNtPathName_U(
            dos.as_ptr(),
            &raw mut full,
            &raw mut file_part,
            &raw mut relative,
        )
    };
    if made as u8 == 0 {
        return None;
    }
    let file_part = place_in(full.buffer as usize, file_part as usize);
    // SAFETY: the path ntdll made: its buffer a block of the process heap it allocated for the
    // path, terminated, which the relative name and the file part point into, and nothing frees.
    let full = unsafe { HeapString::adopt(full) };
    Some(NtPathName {
        full,
        relative,
        file_part,
    })
}

/// RtlGetFullPathName_U: a NUL-terminated path made full against the current directory (folded,
/// no lookup) into `out`: the bytes it takes, its terminator's left out (zero for a path ntdll
/// cannot make full; past `out`'s room the bytes it needs, nothing written), and where its last
/// component starts in `out`, in units (none when it ends in a separator).
pub fn get_full_path_name(path: &[u16], out: &mut [u16]) -> (usize, Option<usize>) {
    assert_eq!(path.last(), Some(&0), "the path is NUL-terminated");
    let mut part = core::ptr::null_mut();
    // SAFETY: ntdll's export, over the terminated path and into the buffer of its size.
    let bytes = unsafe {
        nt::RtlGetFullPathName_U(
            path.as_ptr(),
            (2 * out.len()) as u32,
            out.as_mut_ptr(),
            &raw mut part,
        )
    } as usize;
    (bytes, place_in(out.as_ptr() as usize, part as usize))
}

/// RtlDoesFileExists_U: whether a NUL-terminated DOS path names a file or a directory.
pub fn does_file_exist(path: &[u16]) -> bool {
    assert_eq!(path.last(), Some(&0), "the path is NUL-terminated");
    // SAFETY: ntdll's export, over the terminated path.
    unsafe { nt::RtlDoesFileExists_U(path.as_ptr()) != 0 }
}

/// RtlDetermineDosPathNameType_U: what a NUL-terminated DOS path is (RTL_PATH_TYPE: 5 a relative
/// name).
pub fn dos_path_name_type(path: &[u16]) -> u32 {
    assert_eq!(path.last(), Some(&0), "the path is NUL-terminated");
    // SAFETY: ntdll's export, over the terminated path.
    unsafe { nt::RtlDetermineDosPathNameType_U(path.as_ptr()) }
}
