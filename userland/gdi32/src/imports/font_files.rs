//! The font files: found through kernel32, opened through ntdll.

use rtl::status::{checked, NtStatus};

use super::raw;

/// The UNICODE_STRING and OBJECT_ATTRIBUTES ntdll takes here.
pub type UnicodeString = rtl::nt::UnicodeString<*mut u16>;
pub type ObjectAttributes = rtl::nt::ObjectAttributes<u32, *const UnicodeString, *const u8>;

// NtOpenFile's rights, sharing, options and attributes for reading a font file.
use rtl::file::{FILE_NON_DIRECTORY_FILE, FILE_SHARE_READ, FILE_SYNCHRONOUS_IO_NONALERT};
use rtl::nt::access::{FILE_READ_DATA, SYNCHRONIZE};
use rtl::nt::OBJ_CASE_INSENSITIVE;

/// SearchPathW: the full path of the file `name` (NUL-terminated) in the directory `directory`
/// (NUL-terminated; none: the search path, the current directory on it) into `out`: its length,
/// 0 with SearchPathW's last error when it is not there (or does not fit).
pub fn search_path(directory: Option<&[u16]>, name: &[u16], out: &mut [u16]) -> usize {
    debug_assert_eq!(name.last(), Some(&0), "a terminated name");
    let directory = directory.map_or(core::ptr::null(), <[u16]>::as_ptr);
    // SAFETY: the names are NUL-terminated (the contract above); the call writes at most the
    // buffer's units; no extension, no file part.
    let length = unsafe {
        raw::SearchPathW(
            directory,
            name.as_ptr(),
            core::ptr::null(),
            out.len() as u32,
            out.as_mut_ptr(),
            core::ptr::null_mut(),
        )
    } as usize;
    if length >= out.len() {
        0
    } else {
        length
    }
}

/// An open file, its handle closed when dropped.
pub struct OpenFile(u32);

impl OpenFile {
    /// The file at the full DOS path `path` (NUL-terminated), opened for reading through ntdll, as
    /// Windows 2000's gdi32 opens a font file: no last error is touched. The open's status for a
    /// path that does not convert or a file that does not open.
    pub fn open(path: &[u16]) -> Result<OpenFile, NtStatus> {
        debug_assert_eq!(path.last(), Some(&0), "a terminated path");
        let mut name = UnicodeString {
            length: 0,
            maximum_length: 0,
            buffer: core::ptr::null_mut(),
        };
        // SAFETY: the path is NUL-terminated; the call writes the name (its buffer the process
        // heap's), with no file part or relative name asked for.
        let converted = unsafe {
            raw::RtlDosPathNameToNtPathName_U(
                path.as_ptr(),
                &raw mut name,
                core::ptr::null_mut(),
                core::ptr::null_mut(),
            )
        };
        if converted == 0 {
            return Err(NtStatus(rtl::status::STATUS_OBJECT_NAME_INVALID));
        }
        let attributes = ObjectAttributes {
            length: core::mem::size_of::<ObjectAttributes>() as u32,
            root_directory: 0,
            object_name: &raw const name,
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor: core::ptr::null(),
            security_quality_of_service: core::ptr::null(),
        };
        let mut handle = 0u32;
        let mut io_status = rtl::nt::IoStatusBlock::<u32>::default();
        // SAFETY: the attributes and their name are ours, alive for the call; the call writes the
        // handle and the status block, both ours.
        let status = unsafe {
            raw::NtOpenFile(
                &raw mut handle,
                FILE_READ_DATA | SYNCHRONIZE,
                &raw const attributes,
                &raw mut io_status,
                FILE_SHARE_READ,
                FILE_SYNCHRONOUS_IO_NONALERT | FILE_NON_DIRECTORY_FILE,
            )
        };
        // SAFETY: the name's buffer, the process heap's block the conversion made, freed once.
        unsafe { raw::RtlFreeHeap(raw::process_heap(), 0, name.buffer.cast()) };
        checked(status)?;
        Ok(OpenFile(handle))
    }

    /// The handle, for a service to read the file through.
    pub fn handle(&self) -> usize {
        self.0 as usize
    }
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        // SAFETY: our own handle, closed once.
        unsafe { raw::NtClose(self.0) };
    }
}

/// GetSystemWindowsDirectoryW: the system root (`C:\WINNT`) into `buffer`, its length in units;
/// 0 when it does not fit.
pub fn system_windows_directory(buffer: &mut [u16]) -> usize {
    // SAFETY: the call writes at most the buffer's units.
    let length =
        unsafe { raw::GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if length as usize >= buffer.len() {
        0
    } else {
        length as usize
    }
}
