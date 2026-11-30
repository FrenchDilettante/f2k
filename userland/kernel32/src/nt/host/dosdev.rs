//! The object namespace's stand-ins for the DOS devices: a `\??` holding the links `C:` and `NUL`
//! and a directory beside them, listed one entry at a time and queried as the kernel answers.

use super::services::answer;

/// `\??`'s entries: each name, its type, and a link's target.
const ENTRIES: [(&str, &str, &str); 3] = [
    ("C:", "SymbolicLink", "\\Device\\HarddiskVolume1"),
    ("Global", "Directory", ""),
    ("NUL", "SymbolicLink", "\\Device\\Null"),
];

/// The handle a link's open hands out: its entry's index past this.
const LINKS: u32 = 0x60;

fn units(text: &str) -> std::vec::Vec<u16> {
    text.encode_utf16().collect()
}

/// NtOpenSymbolicLinkObject: a link of `\??` by name (any case), STATUS_OBJECT_NAME_NOT_FOUND for
/// another.
pub unsafe extern "system" fn NtOpenSymbolicLinkObject(
    handle: *mut u32,
    _access: u32,
    attributes: *const crate::nt::ObjectAttributes,
) -> u32 {
    let status = answer();
    if status != 0 {
        return status;
    }
    // SAFETY: the caller's attributes and their name.
    let name = unsafe { (*(*attributes).object_name).units() };
    let name = std::string::String::from_utf16_lossy(name);
    let found = ENTRIES
        .iter()
        .position(|(entry, kind, _)| *kind == "SymbolicLink" && entry.eq_ignore_ascii_case(&name));
    let Some(index) = found else {
        return 0xC000_0034;
    };
    // SAFETY: the caller's handle slot.
    unsafe { handle.write(LINKS + index as u32) };
    0
}

/// NtQuerySymbolicLinkObject: the target and its terminator when they fit the string's room
/// (with ReturnedLength), STATUS_BUFFER_TOO_SMALL otherwise; ReturnedLength their size.
pub unsafe extern "system" fn NtQuerySymbolicLinkObject(
    handle: u32,
    target: *mut crate::nt::UnicodeString,
    returned: *mut u32,
) -> u32 {
    let mut text = units(ENTRIES[(handle - LINKS) as usize].2);
    text.push(0);
    // SAFETY: the caller's length.
    unsafe { returned.write(2 * text.len() as u32) };
    // SAFETY: the caller's string.
    let string = unsafe { &mut *target };
    if 2 * text.len() > usize::from(string.maximum_length) {
        return 0xC000_0023;
    }
    // SAFETY: the string's buffer, of its room.
    unsafe {
        string
            .buffer
            .copy_from_nonoverlapping(text.as_ptr(), text.len())
    };
    string.length = 2 * (text.len() as u16 - 1);
    0
}

/// NtQueryDirectoryObject: one entry at a time from the context, as the kernel lays it out (the
/// entry, a zeroed one, then its strings, their addresses the buffer's own);
/// STATUS_NO_MORE_ENTRIES past the last.
pub unsafe extern "system" fn NtQueryDirectoryObject(
    _handle: u32,
    buffer: *mut u8,
    length: u32,
    _single: u32,
    restart: u32,
    context: *mut u32,
    returned: *mut u32,
) -> u32 {
    // SAFETY: the caller's context.
    let index = if restart != 0 {
        0
    } else {
        unsafe { context.read() }
    };
    let Some(&(name, kind, _)) = ENTRIES.get(index as usize) else {
        return 0x8000_001A;
    };
    let (name, kind) = (units(name), units(kind));
    let mut bytes = std::vec![0u8; 32];
    let base = buffer as usize as u32;
    for (at, text) in [(0, &name), (8, &kind)] {
        let address = base + bytes.len() as u32;
        bytes[at..at + 2].copy_from_slice(&(2 * text.len() as u16).to_le_bytes());
        bytes[at + 2..at + 4].copy_from_slice(&(2 * text.len() as u16 + 2).to_le_bytes());
        bytes[at + 4..at + 8].copy_from_slice(&address.to_le_bytes());
        bytes.extend(text.iter().chain([&0]).flat_map(|unit| unit.to_le_bytes()));
    }
    if bytes.len() > length as usize {
        return 0xC000_0023;
    }
    // SAFETY: the caller's buffer, of `length` bytes.
    unsafe { buffer.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    // SAFETY: the caller's context.
    unsafe { context.write(index + 1) };
    // SAFETY: the caller's length.
    unsafe { returned.write(bytes.len() as u32) };
    0
}
