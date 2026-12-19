//! QueryDosDevice (A and W), as Windows 2000's kernel32 makes it: the DOS devices are the
//! symbolic links in the object directory `\??` (made by the kernel and smss), read through
//! NtOpenDirectoryObject, NtOpenSymbolicLinkObject, NtQuerySymbolicLinkObject and
//! NtQueryDirectoryObject. DefineDosDevice is the base server's (csrss's) on Windows 2000, and not
//! here.

use rtl::winerror::ERROR_INSUFFICIENT_BUFFER;

use super::*;
use crate::base::OBJ_CASE_INSENSITIVE;
use crate::edge::{CallerChar, CallerStr, OutBuf, Text};
use crate::error::answer;

/// DIRECTORY_QUERY and SYMBOLIC_LINK_QUERY: what the call opens `\??` and a link with.
const DIRECTORY_QUERY: u32 = 0x0001;
const SYMBOLIC_LINK_QUERY: u32 = 0x0001;

/// STATUS_NO_MORE_ENTRIES: a directory's listing is done.
const STATUS_NO_MORE_ENTRIES: u32 = 0x8000_001A;
/// STATUS_BUFFER_TOO_SMALL: a name or a target past the caller's buffer.
const STATUS_BUFFER_TOO_SMALL: u32 = 0xC000_0023;

/// The object type a DOS device is.
const SYMBOLIC_LINK: &str = "SymbolicLink";

/// The OBJECT_ATTRIBUTES of `name`, case-insensitive, relative to `root` (none: absolute).
fn attributes(root: u32, name: &UnicodeString) -> ObjectAttributes {
    ObjectAttributes {
        length: 24,
        root_directory: root,
        object_name: core::ptr::from_ref(name),
        attributes: OBJ_CASE_INSENSITIVE,
        security_descriptor: core::ptr::null(),
        security_quality_of_service: core::ptr::null(),
    }
}

/// The answer being built: the characters written so far into kernel32's buffer of the caller's
/// size.
struct Answer {
    units: HeapArray<u16>,
    room: usize,
    written: usize,
}

impl Answer {
    /// `text` and its terminator at the end of what is written: STATUS_BUFFER_TOO_SMALL, nothing
    /// written, when they do not fit.
    fn push(&mut self, text: &[u16]) -> Result<(), Failure> {
        let end = self.written + text.len();
        if end >= self.room {
            return Err(Failure::Status(STATUS_BUFFER_TOO_SMALL));
        }
        self.units[self.written..end].copy_from_slice(text);
        self.units[end] = 0;
        self.written = end + 1;
        Ok(())
    }

    /// The final terminator, the MULTI_SZ's end: ERROR_INSUFFICIENT_BUFFER when it does not fit.
    /// The characters written, the answer.
    fn end(&mut self) -> Result<u32, Failure> {
        if self.written >= self.room {
            return Err(Failure::Error(ERROR_INSUFFICIENT_BUFFER));
        }
        self.units[self.written] = 0;
        self.written += 1;
        Ok(self.written as u32)
    }
}

/// One DOS device's target: the link `name` in `\??` opened and queried into the buffer (its
/// room the caller's, as a counted string's MaximumLength: `ucchMax * 2` as a word, as Windows
/// 2000's call makes it), the target and its terminator then the list's terminator.
fn target(directory: u32, name: &mut Wide, buffer: &mut Answer) -> Result<u32, Failure> {
    let length = name.length;
    let string = crate::base::unicode_string(&mut name.units, length);
    let link =
        ntcall::open_symbolic_link_object(SYMBOLIC_LINK_QUERY, &attributes(directory, &string))
            .map_err(Failure::Status)?;
    let mut target = UnicodeString {
        length: 0,
        maximum_length: (buffer.room * 2) as u16,
        buffer: buffer.units.as_mut_ptr(),
    };
    let mut returned = 0;
    let queried = ntcall::query_symbolic_link_object(link, &mut target, &mut returned);
    let _ = ntcall::close(link);
    queried.map_err(Failure::Status)?;
    // The target and its terminator are in the buffer.
    buffer.written = returned as usize / 2;
    buffer.end()
}

/// One entry of an OBJECT_DIRECTORY_INFORMATION array in `buffer` (whose strings' addresses are
/// the buffer's own): its name and its type name, as offsets and lengths in the buffer.
fn entry(buffer: &[u8], index: usize) -> Option<(&[u8], &[u8])> {
    let base = buffer.as_ptr() as usize as u32;
    let string = |at: usize| {
        let field = buffer.get(at..at + 8)?;
        let length = usize::from(u16::from_le_bytes([field[0], field[1]]));
        let address = u32::from_le_bytes([field[4], field[5], field[6], field[7]]);
        let start = address.wrapping_sub(base) as usize;
        buffer.get(start..start.checked_add(length)?)
    };
    Some((string(16 * index)?, string(16 * index + 8)?))
}

/// The DOS devices' names, each the name of a symbolic link in `\??` (a listing of one entry at a
/// time, as Windows 2000's call lists them), each terminated, then the list's terminator.
fn names(directory: u32, buffer: &mut Answer) -> Result<u32, Failure> {
    let mut information = [0u8; 1024];
    let mut context = 0;
    let mut restart = true;
    loop {
        let mut returned = 0;
        let listed = ntcall::query_directory_object(
            directory,
            &mut information,
            true,
            restart,
            &mut context,
            &mut returned,
        );
        restart = false;
        match listed {
            Ok(STATUS_NO_MORE_ENTRIES) | Err(STATUS_NO_MORE_ENTRIES) => break,
            Err(status) => return Err(Failure::Status(status)),
            Ok(_) => {}
        }
        let Some((name, kind)) = entry(&information, 0) else {
            break;
        };
        let is_link = kind.len() == 2 * SYMBOLIC_LINK.len()
            && kind
                .as_chunks::<2>()
                .0
                .iter()
                .zip(SYMBOLIC_LINK.bytes())
                .all(|(unit, byte)| *unit == [byte, 0]);
        if is_link {
            let mut units = [0u16; 512];
            let count = (name.len() / 2).min(units.len());
            for (unit, pair) in units.iter_mut().zip(name.as_chunks::<2>().0.iter()) {
                *unit = u16::from_le_bytes(*pair);
            }
            buffer.push(&units[..count])?;
        }
    }
    buffer.end()
}

/// QueryDosDeviceW's work: `\??` opened for query (its failure the call's); with a name, that
/// device's target ([`target`]); without one, every device's name ([`names`]). The answer is the
/// characters written, both terminators included; a buffer too small is ERROR_INSUFFICIENT_BUFFER
/// (STATUS_BUFFER_TOO_SMALL's error), a device that is none ERROR_FILE_NOT_FOUND
/// (STATUS_OBJECT_NAME_NOT_FOUND's). The W form's buffer gets what was written however the call
/// ends; the A form's the answer only, converted, on success.
fn query_dos_device(name: Option<CallerStr<'_>>, mut text: Text<'_>) -> Result<u32, Failure> {
    let mut name = name.map(|name| super::name(&name)).transpose()?;
    let room = text.len();
    let mut buffer = Answer {
        units: HeapArray::new(room.max(1))?,
        room,
        written: 0,
    };
    let mut root: [u16; 3] = rtl::cstr::ascii_units("\\??");
    let string = crate::base::unicode_string(&mut root, 3);
    let directory = ntcall::open_directory_object(DIRECTORY_QUERY, &attributes(0, &string))
        .map_err(Failure::Status)?;
    let answered = match &mut name {
        Some(name) => target(directory, name, &mut buffer),
        None => names(directory, &mut buffer),
    };
    let _ = ntcall::close(directory);
    let written = buffer.written.min(room);
    if answered.is_ok() || matches!(text, Text::Wide(_)) {
        text.put(&buffer.units[..written]);
    }
    answered
}

/// QueryDosDeviceA and QueryDosDeviceW's shared body.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string; `buffer` holds `size` of the form's characters.
unsafe fn query_dos_device_as<C: CallerChar>(name: *const C, buffer: *mut C, size: u32) -> u32 {
    // SAFETY: the caller's string when given, and its buffer (the contract).
    let name = unsafe { C::optional_string(name) };
    // SAFETY: as above.
    let text = C::text(unsafe { OutBuf::new(buffer, size as usize) });
    answer(query_dos_device(name, text), 0)
}

/// QueryDosDeviceA (see [`query_dos_device`]).
///
/// # Safety
///
/// `name` is null or a NUL-terminated string; `buffer` holds `size` bytes.
#[unsafe(export_name = "f2k_export_QueryDosDeviceA")]
pub unsafe extern "system" fn query_dos_device_a(
    name: *const u8,
    buffer: *mut u8,
    size: u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { query_dos_device_as(name, buffer, size) }
}

/// QueryDosDeviceW (see [`query_dos_device`]).
///
/// # Safety
///
/// `name` is null or a NUL-terminated string; `buffer` holds `size` characters.
#[unsafe(export_name = "f2k_export_QueryDosDeviceW")]
pub unsafe extern "system" fn query_dos_device_w(
    name: *const u16,
    buffer: *mut u16,
    size: u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { query_dos_device_as(name, buffer, size) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nt::CLOSED;

    fn wide(text: &str) -> std::vec::Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// QueryDosDeviceW of `name` (none: the list) into `size` characters: the answer, the last
    /// error, and the buffer.
    fn query(name: Option<&str>, size: usize) -> (u32, u32, std::vec::Vec<u16>) {
        crate::base::set_last_error(0);
        let name = name.map(wide);
        let mut buffer = std::vec![0xFFFFu16; size];
        // SAFETY: a terminated string and a buffer of `size` characters.
        let answered = unsafe {
            query_dos_device_w(
                name.as_ref()
                    .map_or(core::ptr::null(), |name| name.as_ptr()),
                buffer.as_mut_ptr(),
                size as u32,
            )
        };
        (answered, crate::base::last_error(), buffer)
    }

    /// A device's target, terminated twice; the count includes both terminators.
    #[test]
    fn a_device_s_target() {
        let (answered, error, buffer) = query(Some("nul"), 32);
        assert_eq!((answered, error), (14, 0));
        assert_eq!(&buffer[..14], &wide("\\Device\\Null\0")[..]);
        let (answered, error, _) = query(Some("F2KNONE"), 32);
        assert_eq!((answered, error), (0, 2), "ERROR_FILE_NOT_FOUND");
        assert!(
            CLOSED.with(|closed| !closed.borrow().is_empty()),
            "handles closed"
        );
    }

    /// A buffer too small for the target, or for the second terminator, is
    /// ERROR_INSUFFICIENT_BUFFER.
    #[test]
    fn a_target_past_the_buffer() {
        let (answered, error, _) = query(Some("NUL"), 5);
        assert_eq!((answered, error), (0, ERROR_INSUFFICIENT_BUFFER));
        let (answered, error, buffer) = query(Some("NUL"), 13);
        assert_eq!((answered, error), (0, ERROR_INSUFFICIENT_BUFFER));
        assert_eq!(
            &buffer[..13],
            &wide("\\Device\\Null")[..],
            "the target written"
        );
    }

    /// The list: every link's name, a directory skipped, then the list's terminator.
    #[test]
    fn the_list_of_devices() {
        let (answered, error, buffer) = query(None, 64);
        assert_eq!((answered, error), (8, 0));
        assert_eq!(&buffer[..8], &wide("C:\0NUL\0")[..]);
        let (answered, error, _) = query(None, 7);
        assert_eq!((answered, error), (0, ERROR_INSUFFICIENT_BUFFER));
    }
}
