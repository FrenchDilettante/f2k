//! The registry calls: RegCreateKeyEx, RegOpenKeyEx and RegOpenKey, RegCloseKey, RegDeleteKey,
//! RegEnumKey, RegSetValueEx and RegQueryValueEx, RegSetValue and RegQueryValue, W and A, and the
//! Win 3.1-era W forms RegCreateKeyW, RegDeleteValueW, RegFlushKey and RegConnectRegistryW, as
//! Windows 2000's advapi32 runs them: user-mode code over ntdll's key services (NtCreateKey,
//! NtOpenKey...), a failed service's NTSTATUS mapped to the Win32 error the call returns through
//! RtlNtStatusToDosError. The calls return their error and leave the last error alone.
//!
//! The W forms carry their wrapper's own rules, on top of the shared core: RegCreateKeyW answers
//! a null subkey with ERROR_BADKEY (an empty one names the root itself), a name past the key-name
//! limit with ERROR_INVALID_PARAMETER rather than the Ex calls' ERROR_MORE_DATA, and writes the
//! result (NULL) before the key is made, so a null result place faults the caller with no key left
//! behind; RegFlushKey answers the performance keys with a no-op success; RegConnectRegistryW's
//! local path (a null or empty machine name) echoes the handle back unvalidated, a named machine
//! going to the network binders F2K does not have (ERROR_BAD_NETPATH).
//!
//! The predefined keys (HKEY_CLASSES_ROOT 0x80000000 to HKEY_DYN_DATA 0x80000006) stand for
//! their NT keys: HKEY_LOCAL_MACHINE `\Registry\Machine`, HKEY_USERS `\Registry\User`,
//! HKEY_CURRENT_USER the current user's hive (RtlOpenCurrentUser), HKEY_CLASSES_ROOT
//! `\Registry\Machine\Software\Classes`, HKEY_CURRENT_CONFIG the current hardware profile; each
//! is opened at its first use in the process and kept, and RegCloseKey of one closes what it
//! kept (the next use opens it again). HKEY_PERFORMANCE_DATA and HKEY_DYN_DATA (Windows 95's)
//! have no key: ERROR_INVALID_HANDLE.
//!
//! The A calls convert their names to Unicode and call the W core; their string values
//! (REG_SZ, REG_EXPAND_SZ, REG_MULTI_SZ) are kept in Unicode, converted on the way in, and on the
//! way out converted in the caller's buffer, where the Unicode data is read first: the sizes they
//! report are the ANSI ones. A string value set without its terminator gets one (as the capture
//! of Windows 2000 reads it back).
//!
//! The exports take the caller's strings, buffers and out parameters as slices and [`Out`]s; a
//! buffer at a null address with a length is one the call cannot reach: ERROR_NOACCESS, as a
//! service answers an address it cannot write.

use core::sync::atomic::{AtomicU32, Ordering};

use rtl::cstr;
// The key rights the calls ask for.
use rtl::nt::access::{DELETE, MAXIMUM_ALLOWED};
// OBJECT_ATTRIBUTES' attributes: the handle inherited, the name compared case-insensitively.
use rtl::nt::{OBJ_CASE_INSENSITIVE, OBJ_INHERIT};
use rtl::status::{
    NtStatus,
    STATUS_BUFFER_OVERFLOW,
    STATUS_INVALID_HANDLE,
    STATUS_NO_MEMORY,
    STATUS_OBJECT_NAME_NOT_FOUND,
};
use rtl::winerror::{
    ERROR_BADKEY,
    ERROR_BAD_NETPATH,
    ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_DATA,
    ERROR_INVALID_HANDLE,
    ERROR_INVALID_PARAMETER,
    ERROR_MORE_DATA,
    ERROR_NOACCESS,
    ERROR_NOT_ENOUGH_MEMORY,
    ERROR_SUCCESS,
};

use crate::imports::{self as nt, Counted, HeapBlock, KeyAttributes, Wide};
use crate::{caller_bytes, Out};

/// The value types whose data is text.
pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_MULTI_SZ: u32 = 7;

/// The information classes the calls read: KEY_BASIC_INFORMATION (its name at offset 16) and
/// KEY_VALUE_PARTIAL_INFORMATION (its type at 4, its data's length at 8, the data at 12).
const KEY_BASIC_INFORMATION: u32 = 0;
const KEY_VALUE_PARTIAL_INFORMATION: u32 = 2;
const BASIC_NAME: usize = 16;
const PARTIAL_DATA: usize = 12;

/// The predefined keys: their first handle value and how many there are.
const PREDEFINED_FIRST: u32 = 0x8000_0000;
const PREDEFINED_COUNT: usize = 7;

/// The performance keys: HKEY_PERFORMANCE_DATA (the predefined table's index 4),
/// HKEY_PERFORMANCE_TEXT and HKEY_PERFORMANCE_NLSTEXT, which stand for no key of their own.
pub(crate) const PERFORMANCE_KEYS: [u32; 3] = [0x8000_0004, 0x8000_0050, 0x8000_0060];

/// Whether `key` is one of the performance keys.
pub(crate) fn is_performance_key(key: u32) -> bool {
    PERFORMANCE_KEYS.contains(&key)
}

/// The longest key name, in units (a subkey's name, as RegEnumKey reads it).
const MAX_KEY_NAME: usize = 255;

/// The predefined keys' NT handles, once opened (zero before).
static PREDEFINED: [AtomicU32; PREDEFINED_COUNT] = [const { AtomicU32::new(0) }; PREDEFINED_COUNT];

/// A SECURITY_ATTRIBUTES, as RegCreateKeyEx reads it: its length, its security descriptor and
/// whether the handle is inherited.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SecurityAttributes {
    pub length: u32,
    pub security_descriptor: usize,
    pub inherit_handle: u32,
}

/// Whether a value's data is text.
pub fn is_text(kind: u32) -> bool {
    matches!(kind, REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ)
}

/// The predefined key `key` is, by its place (HKEY_CLASSES_ROOT first).
pub fn predefined(key: u32) -> Option<usize> {
    let index = key.wrapping_sub(PREDEFINED_FIRST) as usize;
    (index < PREDEFINED_COUNT).then_some(index)
}

/// The Win32 error a failed service's status maps to.
pub(crate) fn error(status: NtStatus) -> u32 {
    nt::dos_error(status)
}

/// A service's answer as a call's error: ERROR_SUCCESS, or its status's.
fn code(answer: Result<(), NtStatus>) -> u32 {
    answer.map_or_else(error, |()| ERROR_SUCCESS)
}

/// Write `value` to the out parameter, when the caller gave one.
pub(crate) fn give(out: Option<&mut Out<'_, u32>>, value: u32) {
    if let Some(out) = out {
        out.set(value);
    }
}

/// The caller's NUL-terminated string at `text`, its terminator left out (the empty string for
/// null).
///
/// # Safety
///
/// `text` is null, or an aligned NUL-terminated string the call may read for `'a`.
unsafe fn wide_text<'a>(text: *const u16) -> &'a [u16] {
    if text.is_null() {
        return &[];
    }
    // SAFETY: the caller's contract.
    unsafe { cstr::units_until_nul(text) }
}

/// The caller's NUL-terminated ANSI string at `text`, its terminator left out (the empty string
/// for null).
///
/// # Safety
///
/// `text` is null, or a NUL-terminated string the call may read for `'a`.
unsafe fn ansi_text<'a>(text: *const u8) -> &'a [u8] {
    if text.is_null() {
        return &[];
    }
    // SAFETY: the caller's contract.
    unsafe { cstr::bytes_until_nul(text) }
}

/// The bytes of the caller's NUL-terminated string at `text`, its terminator's included: none for
/// null (a string the call cannot reach).
///
/// # Safety
///
/// `text` is null, or an aligned NUL-terminated string the call may read for `'a`.
unsafe fn wide_text_bytes<'a>(text: *const u16) -> Option<&'a [u8]> {
    if text.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    let units = unsafe { cstr::units_until_nul(text) };
    // SAFETY: the units read above and their terminator.
    unsafe { caller_bytes(text.cast(), 2 * units.len() + 2) }
}

/// The NT path of a predefined key opened by its name.
fn predefined_path(index: usize) -> Option<&'static [u8]> {
    match index {
        0 => Some(b"\\Registry\\Machine\\Software\\Classes"),
        2 => Some(b"\\Registry\\Machine"),
        3 => Some(b"\\Registry\\User"),
        5 => Some(b"\\Registry\\Machine\\System\\CurrentControlSet\\Hardware Profiles\\Current"),
        _ => None,
    }
}

/// Open predefined key `index`: its NT handle, or the status.
fn open_predefined(index: usize) -> Result<u32, NtStatus> {
    if index == 1 {
        return nt::open_current_user(MAXIMUM_ALLOWED);
    }
    let path = predefined_path(index).ok_or(NtStatus(STATUS_INVALID_HANDLE))?;
    let mut units = [0u16; 80];
    let length = rtl::cstr::ascii_into(&mut units, path);
    let name = Counted::new(&units[..length]);
    nt::open_key(&attributes(0, &name, false), MAXIMUM_ALLOWED)
}

/// The NT handle `key` stands for: itself, or a predefined key's, opened at its first use. A
/// predefined key that cannot be opened is the open's error.
pub(crate) fn map(key: u32) -> Result<u32, u32> {
    let Some(index) = predefined(key) else {
        return Ok(key);
    };
    let kept = PREDEFINED[index].load(Ordering::Acquire);
    if kept != 0 {
        return Ok(kept);
    }
    let opened = open_predefined(index).map_err(error)?;
    match PREDEFINED[index].compare_exchange(0, opened, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => Ok(opened),
        Err(other) => {
            // Another thread opened it first: its handle is the one kept.
            let _ = nt::close(opened);
            Ok(other)
        }
    }
}

/// The ANSI string `text` converted to Unicode: ERROR_NOT_ENOUGH_MEMORY when the heap has no
/// room for it.
fn wide(text: &[u8]) -> Result<Wide, u32> {
    nt::ansi_to_unicode(text).map_err(|status| {
        if status == NtStatus(STATUS_NO_MEMORY) {
            ERROR_NOT_ENOUGH_MEMORY
        } else {
            error(status)
        }
    })
}

/// A zeroed block of `size` bytes of the process heap: ERROR_NOT_ENOUGH_MEMORY when it has no
/// room.
pub(crate) fn block(size: usize) -> Result<HeapBlock, u32> {
    HeapBlock::new(size).ok_or(ERROR_NOT_ENOUGH_MEMORY)
}

/// The OBJECT_ATTRIBUTES naming `name` below `root` (zero: an absolute name).
fn attributes<'a>(root: u32, name: &'a Counted, inherit: bool) -> KeyAttributes<'a> {
    KeyAttributes::new(
        root,
        name,
        OBJ_CASE_INSENSITIVE | if inherit { OBJ_INHERIT } else { 0 },
    )
}

/// A handle the calls opened for themselves, closed when dropped.
struct Opened(u32);

impl Drop for Opened {
    fn drop(&mut self) {
        let _ = nt::close(self.0);
    }
}

// --- The W core ----------------------------------------------------------------------------------

/// Create `path` below the NT key `root` key by key, each missing one made, the last with
/// `class` and `access`: what RegCreateKeyEx does once the whole path's create found a key on the
/// way missing. The last key's handle and disposition, or the status.
fn create_levels(
    root: u32,
    path: &Counted,
    class: Option<&Counted>,
    options: u32,
    access: u32,
    inherit: bool,
) -> Result<(u32, u32), NtStatus> {
    let units = path.units();
    let units = units.strip_suffix(&[b'\\' as u16]).unwrap_or(units);
    let mut parent: Option<Opened> = None;
    let mut names = units.split(|&unit| unit == b'\\' as u16).peekable();
    while let Some(name) = names.next() {
        let last = names.peek().is_none();
        let name = Counted::new(name);
        let at = parent.as_ref().map_or(root, |parent| parent.0);
        let (handle, disposition) = nt::create_key(
            &attributes(at, &name, last && inherit),
            if last { access } else { MAXIMUM_ALLOWED },
            if last { class } else { None },
            options,
        )?;
        if last {
            return Ok((handle, disposition));
        }
        parent = Some(Opened(handle));
    }
    Err(NtStatus(STATUS_OBJECT_NAME_NOT_FOUND))
}

/// Whether every key name in `path` fits the key-name limit (one trailing separator ignored), the
/// check the create runs before asking: a name past the limit is ERROR_MORE_DATA.
fn names_fit(path: &Counted) -> bool {
    let units = path.units();
    let units = units.strip_suffix(&[b'\\' as u16]).unwrap_or(units);
    units
        .split(|&unit| unit == b'\\' as u16)
        .all(|name| name.len() <= MAX_KEY_NAME)
}

/// RegCreateKeyExW's core: `path` below `key`, made with every missing key above it.
#[allow(clippy::too_many_arguments)]
fn create_key(
    key: u32,
    path: &Counted,
    class: Option<&Counted>,
    options: u32,
    access: u32,
    inherit: bool,
    result: Option<&mut Out<'_, u32>>,
    disposition: Option<&mut Out<'_, u32>>,
) -> u32 {
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    let root = match map(key) {
        Ok(root) => root,
        Err(code) => {
            give(result, 0);
            return code;
        }
    };
    if !names_fit(path) {
        give(result, 0);
        return ERROR_MORE_DATA;
    }
    let created = match nt::create_key(&attributes(root, path, inherit), access, class, options) {
        Err(NtStatus(STATUS_OBJECT_NAME_NOT_FOUND)) => {
            create_levels(root, path, class, options, access, inherit)
        }
        created => created,
    };
    match created {
        Ok((handle, outcome)) => {
            give(result, handle);
            give(disposition, outcome);
            ERROR_SUCCESS
        }
        Err(status) => {
            give(result, 0);
            error(status)
        }
    }
}

/// RegOpenKeyExW's core: `path` below `key` opened with `access`.
fn open_key(key: u32, path: &Counted, access: u32, result: Option<&mut Out<'_, u32>>) -> u32 {
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    let root = match map(key) {
        Ok(root) => root,
        Err(code) => {
            give(result, 0);
            return code;
        }
    };
    match nt::open_key(&attributes(root, path, false), access) {
        Ok(handle) => {
            give(result, handle);
            ERROR_SUCCESS
        }
        Err(status) => {
            give(result, 0);
            error(status)
        }
    }
}

/// The key `path` names below `key` for a call's own use (`key` itself for the empty path): its
/// NT handle, and the handle to close after when the call opened one.
fn subkey(key: u32, path: &Counted, access: u32) -> Result<(u32, Option<Opened>), u32> {
    if path.is_empty() {
        if key == 0 {
            return Err(ERROR_INVALID_HANDLE);
        }
        return map(key).map(|root| (root, None));
    }
    let mut handle = 0u32;
    let code = open_key(key, path, access, Some(&mut Out::from(&mut handle)));
    match code {
        ERROR_SUCCESS => Ok((handle, Some(Opened(handle)))),
        code => Err(code),
    }
}

/// RegDeleteKeyW's core: `path` below `key` deleted.
fn delete_key(key: u32, path: &Counted) -> u32 {
    let mut handle = 0u32;
    let code = open_key(key, path, DELETE, Some(&mut Out::from(&mut handle)));
    if code != ERROR_SUCCESS {
        return code;
    }
    let handle = Opened(handle);
    self::code(nt::delete_key(handle.0))
}

mod keys;
mod values;

pub use keys::*;
pub(crate) use values::query_buffer;
pub use values::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caller_bytes_mut;

    #[test]
    fn the_predefined_keys_are_seven() {
        assert_eq!(predefined(0x8000_0000), Some(0));
        assert_eq!(predefined(0x8000_0001), Some(1));
        assert_eq!(predefined(0x8000_0006), Some(6));
        assert_eq!(predefined(0x8000_0007), None);
        assert_eq!(predefined(0x7FFF_FFFC), None);
        assert_eq!(predefined(0), None);
        assert_eq!(predefined_path(2), Some(&b"\\Registry\\Machine"[..]));
        assert_eq!(predefined_path(4), None, "HKEY_PERFORMANCE_DATA has no key");
    }

    /// The ANSI string converts to Unicode, its terminator counted on the way in.
    #[test]
    fn a_wide_string_converts_and_goes() {
        // SAFETY: a NUL-terminated string.
        let wide = wide(unsafe { ansi_text(b"Software\\F2K\0".as_ptr()) }).unwrap();
        assert_eq!(
            String::from_utf16(wide.counted().units()).unwrap(),
            "Software\\F2K"
        );
        assert_eq!(wide.terminated_bytes().len(), 2 * 12 + 2);
        assert_eq!(wide.terminated_bytes()[24..], [0, 0]);
        // SAFETY: null is the empty string.
        let empty = super::wide(unsafe { ansi_text(core::ptr::null()) }).unwrap();
        assert!(empty.counted().is_empty());
        assert_eq!(empty.terminated_bytes(), [0, 0]);
    }

    /// An out parameter is read and written at any alignment; a buffer at a null address with a
    /// length is none, with no length the empty one.

    #[test]
    fn the_callers_places_convert_once() {
        let mut bytes = [0u8; 9];
        // SAFETY: a dword's place at an odd address in the local buffer.
        let mut out = unsafe { Out::optional(bytes[1..].as_mut_ptr().cast::<u32>()) }.unwrap();
        out.set(0x1122_3344);
        assert_eq!(out.get(), 0x1122_3344);
        assert_eq!(bytes[1..5], [0x44, 0x33, 0x22, 0x11]);
        // SAFETY: null.
        assert!(unsafe { Out::<u32>::optional(core::ptr::null_mut()) }.is_none());
        // SAFETY: null addresses, with and without a length.
        unsafe {
            assert!(caller_bytes(core::ptr::null(), 4).is_none());
            assert_eq!(caller_bytes(core::ptr::null(), 0), Some(&[][..]));
            assert!(caller_bytes_mut(core::ptr::null_mut(), 0).is_some());
        }
    }
}
