//! The registry calls that read and write a key's subkey names and values: RegEnumKey,
//! RegQueryValueEx, RegSetValueEx, RegSetValue and RegQueryValue, W and A, as Windows 2000's
//! advapi32 runs them over the shared core ([super]).

use rtl::nt::access::{KEY_QUERY_VALUE, KEY_SET_VALUE};
use rtl::pod::Pod;

use super::*;
use crate::{caller_bytes, caller_bytes_mut};

/// A subkey's name as NtEnumerateKey reads it: KEY_BASIC_INFORMATION (its name's length at byte
/// 12) and room for the longest name, in units.
#[repr(C, align(8))]
struct BasicName([u16; BASIC_NAME / 2 + MAX_KEY_NAME + 1]);

impl BasicName {
    /// The name's units.
    fn units(&self) -> &[u16] {
        let length = u32::read_from(self.0.as_bytes(), 12).unwrap_or(0) as usize / 2;
        &self.0[BASIC_NAME / 2..][..length.min(MAX_KEY_NAME + 1)]
    }
}

/// Subkey `index` of `key`'s name, or the error.
fn enum_key(key: u32, index: u32) -> Result<BasicName, u32> {
    if key == 0 {
        return Err(ERROR_INVALID_HANDLE);
    }
    let key = map(key)?;
    let mut name = BasicName([0; BASIC_NAME / 2 + MAX_KEY_NAME + 1]);
    nt::enumerate_key(key, index, KEY_BASIC_INFORMATION, name.0.as_bytes_mut()).map_err(error)?;
    Ok(name)
}

/// What a value query found: its error (ERROR_SUCCESS, ERROR_MORE_DATA when the data did not
/// fit, another for no value), its type and its data's size in bytes.
struct Found {
    code: u32,
    kind: u32,
    size: u32,
}

/// Query `name`'s value of the NT key `key` into `data` (none: the type and the size alone): the
/// data is written only when it fits whole.
fn query_value(key: u32, name: &Counted, data: Option<&mut [u8]>) -> Found {
    /// KEY_VALUE_PARTIAL_INFORMATION with room for short data.
    #[repr(C, align(8))]
    struct Partial([u8; PARTIAL_DATA + 256]);
    let mut partial = Partial([0; PARTIAL_DATA + 256]);
    let whole_here =
        match nt::query_value_key(key, name, KEY_VALUE_PARTIAL_INFORMATION, &mut partial.0) {
            Ok(_) => true,
            Err(NtStatus(STATUS_BUFFER_OVERFLOW)) => false,
            Err(status) => {
                return Found {
                    code: error(status),
                    kind: 0,
                    size: 0,
                }
            }
        };
    let word = |at: usize| u32::from_le_bytes(partial.0[at..at + 4].try_into().unwrap());
    let mut found = Found {
        code: ERROR_SUCCESS,
        kind: word(4),
        size: word(8),
    };
    let Some(data) = data else {
        return found;
    };
    if found.size as usize > data.len() {
        found.code = ERROR_MORE_DATA;
        return found;
    }
    let size = found.size as usize;
    if whole_here {
        if let Some(bytes) = partial.0.get(PARTIAL_DATA..PARTIAL_DATA + size) {
            data[..size].copy_from_slice(bytes);
            return found;
        }
    }
    // Data longer than the buffer above: read again, whole.
    let mut whole = match block(PARTIAL_DATA + size) {
        Ok(whole) => whole,
        Err(code) => {
            found.code = code;
            return found;
        }
    };
    match nt::query_value_key(key, name, KEY_VALUE_PARTIAL_INFORMATION, whole.bytes_mut()) {
        Ok(_) => {}
        // The value grew in between.
        Err(NtStatus(STATUS_BUFFER_OVERFLOW)) => {
            found.code = ERROR_MORE_DATA;
            return found;
        }
        Err(status) => {
            found.code = error(status);
            return found;
        }
    }
    data[..size].copy_from_slice(&whole.bytes()[PARTIAL_DATA..]);
    found
}

/// RegQueryValueExW's core over the NT key `key`: the type, the size and, when it fits, the
/// data. A failure leaves the type, and the size when data was given, as they were; with no data
/// the size is zeroed.
fn query_value_w(
    key: u32,
    name: &Counted,
    kind: Option<&mut Out<'_, u32>>,
    data: Option<&mut [u8]>,
    size: Option<&mut Out<'_, u32>>,
) -> u32 {
    let no_data = data.is_none();
    let found = query_value(key, name, data);
    if found.code != ERROR_SUCCESS && found.code != ERROR_MORE_DATA {
        if no_data {
            give(size, 0);
        }
        return found.code;
    }
    give(kind, found.kind);
    give(size, found.size);
    found.code
}

/// RegQueryValueExA's core over the NT key `key`: as the W core, a string value converted to the
/// ANSI code page in the caller's buffer, its sizes the ANSI ones.
fn query_value_a(
    key: u32,
    name: &Counted,
    kind: Option<&mut Out<'_, u32>>,
    mut data: Option<&mut [u8]>,
    size: Option<&mut Out<'_, u32>>,
) -> u32 {
    let found = query_value(key, name, data.as_deref_mut());
    if found.code != ERROR_SUCCESS && found.code != ERROR_MORE_DATA {
        if data.is_none() {
            give(size, 0);
        }
        return found.code;
    }
    if !is_text(found.kind) {
        give(kind, found.kind);
        give(size, found.size);
        return found.code;
    }
    // The Unicode text, in a block of our own: copied from the caller's buffer when it was read
    // there (its conversion overwrites it from the start), read again otherwise.
    let mut text = match block(found.size as usize) {
        Ok(text) => text,
        Err(code) => return code,
    };
    match data.as_deref() {
        Some(data) if found.code == ERROR_SUCCESS => {
            text.bytes_mut()
                .copy_from_slice(&data[..found.size as usize]);
        }
        _ => {
            let again = query_value(key, name, Some(text.bytes_mut()));
            if again.code != ERROR_SUCCESS {
                return again.code;
            }
        }
    }
    let ansi = nt::unicode_to_multi_byte_size(text.units());
    let code = match data {
        None => ERROR_SUCCESS,
        Some(data) if ansi as usize > data.len() => ERROR_MORE_DATA,
        Some(data) => {
            nt::unicode_to_multi_byte(&mut data[..ansi as usize], text.units());
            ERROR_SUCCESS
        }
    };
    give(kind, found.kind);
    give(size, ansi);
    code
}

/// RegSetValueExW's core over the NT key `key`: a string value without its terminator gets one.
fn set_value_w(key: u32, name: &Counted, kind: u32, data: &[u8]) -> u32 {
    let unterminated = is_text(kind)
        && data.len() >= 2
        && data.len().is_multiple_of(2)
        && data[data.len() - 2..] != [0, 0];
    let terminated;
    let data = if unterminated {
        let mut block = match block(data.len() + 2) {
            Ok(block) => block,
            Err(code) => return code,
        };
        // The block is zeroed: the terminator is already there, past the data.
        block.bytes_mut()[..data.len()].copy_from_slice(data);
        terminated = block;
        terminated.bytes()
    } else {
        data
    };
    code(nt::set_value_key(key, name, kind, data))
}

/// RegSetValueExA's core over the NT key `key`: string data converted to Unicode first.
fn set_value_a(key: u32, name: &Counted, kind: u32, data: &[u8]) -> u32 {
    if !is_text(kind) {
        return set_value_w(key, name, kind, data);
    }
    let mut wide = match block(2 * data.len()) {
        Ok(wide) => wide,
        Err(code) => return code,
    };
    let units = nt::multi_byte_to_unicode(wide.units_mut(), data);
    set_value_w(key, name, kind, &wide.bytes()[..2 * units])
}
/// RegEnumKeyW: subkey `index`'s name into `name`, `units` long, with its terminator, the subkeys
/// in their names' order; ERROR_MORE_DATA (nothing written) when it does not fit,
/// ERROR_NO_MORE_ITEMS past the last.
///
/// # Safety
///
/// `name` holds `units` units (at any alignment).
#[unsafe(export_name = "f2k_export_RegEnumKeyW")]
pub unsafe extern "system" fn reg_enum_key_w(
    key: u32,
    index: u32,
    name: *mut u16,
    units: u32,
) -> u32 {
    let found = match enum_key(key, index) {
        Ok(found) => found,
        Err(code) => return code,
    };
    let text = found.units();
    if (units as usize) < text.len() + 1 {
        return ERROR_MORE_DATA;
    }
    // SAFETY: the caller's buffer holds `units` units, at least the name's and its terminator's.
    let Some(buffer) = (unsafe { caller_bytes_mut(name.cast(), 2 * (text.len() + 1)) }) else {
        return ERROR_NOACCESS;
    };
    for (pair, unit) in buffer
        .as_chunks_mut()
        .0
        .iter_mut()
        .zip(text.iter().chain([&0]))
    {
        *pair = unit.to_le_bytes();
    }
    ERROR_SUCCESS
}

/// RegEnumKeyA: RegEnumKeyW's name converted into `name`, `bytes` long: when it does not fit, what
/// fits is written, terminated, and the answer is ERROR_MORE_DATA.
///
/// # Safety
///
/// `name` holds `bytes` bytes.
#[unsafe(export_name = "f2k_export_RegEnumKeyA")]
pub unsafe extern "system" fn reg_enum_key_a(
    key: u32,
    index: u32,
    name: *mut u8,
    bytes: u32,
) -> u32 {
    let found = match enum_key(key, index) {
        Ok(found) => found,
        Err(code) => return code,
    };
    // SAFETY: the caller's buffer, of its length (what a counted string's room holds of it).
    let Some(buffer) = (unsafe { caller_bytes_mut(name, bytes.min(0xFFFF) as usize) }) else {
        return ERROR_NOACCESS;
    };
    code(nt::unicode_to_ansi_string(
        &Counted::new(found.units()),
        buffer,
    ))
}

/// The caller's data buffer of a value query and its size: the size's out parameter, and the
/// buffer of the size it holds (none for null data: the call answers the size alone).
///
/// # Safety
///
/// `size` is null or a writable dword; non-null `data` holds the bytes `*size` says.
pub(crate) unsafe fn query_buffer<'a>(
    data: *mut u8,
    size: *mut u32,
) -> (Option<&'a mut [u8]>, Option<Out<'a, u32>>) {
    // SAFETY: the caller's contract.
    let size = unsafe { Out::optional(size) };
    let room = size.as_ref().map_or(0, Out::get);
    let data = if data.is_null() {
        None
    } else {
        // SAFETY: the caller's contract: non-null data of the size's bytes.
        unsafe { caller_bytes_mut(data, room as usize) }
    };
    (data, size)
}

/// RegQueryValueExW: `name`'s value of `key` (the default value for a null or empty name): its
/// type, its size and, when it fits, its data (ERROR_MORE_DATA, the size told, when it does not).
/// Data without a size is ERROR_INVALID_PARAMETER.
///
/// # Safety
///
/// The name is NUL-terminated or null; `data` holds `*size` bytes; the out parameters writable or
/// null.
#[unsafe(export_name = "f2k_export_RegQueryValueExW")]
pub unsafe extern "system" fn reg_query_value_ex_w(
    key: u32,
    name: *const u16,
    _reserved: *mut u32,
    kind: *mut u32,
    data: *mut u8,
    size: *mut u32,
) -> u32 {
    if !data.is_null() && size.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    let key = match map(key) {
        Ok(key) => key,
        Err(code) => return code,
    };
    // SAFETY: the caller's string, out parameters and buffer, each.
    let (name, mut kind) = (unsafe { wide_text(name) }, unsafe { Out::optional(kind) });
    // SAFETY: as above.
    let (data, mut size) = unsafe { query_buffer(data, size) };
    query_value_w(key, &Counted::new(name), kind.as_mut(), data, size.as_mut())
} // jscpd:ignore-start: the ANSI twin below mirrors the W call, by design

/// RegQueryValueExA: RegQueryValueExW of the name converted, a string value in the ANSI code page
/// (its sizes the ANSI ones).
///
/// # Safety
///
/// As RegQueryValueExW's.
#[unsafe(export_name = "f2k_export_RegQueryValueExA")]
pub unsafe extern "system" fn reg_query_value_ex_a(
    key: u32,
    name: *const u8,
    _reserved: *mut u32,
    kind: *mut u32,
    data: *mut u8,
    size: *mut u32,
) -> u32 {
    if !data.is_null() && size.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    let key = match map(key) {
        Ok(key) => key,
        Err(code) => return code,
    };
    // SAFETY: the caller's string, out parameters and buffer, each.
    let (name, mut kind) = (unsafe { ansi_text(name) }, unsafe { Out::optional(kind) });
    // SAFETY: as above.
    let (data, mut size) = unsafe { query_buffer(data, size) };
    match wide(name) {
        Ok(name) => query_value_a(key, &name.counted(), kind.as_mut(), data, size.as_mut()),
        Err(code) => code,
    }
} // jscpd:ignore-end

/// RegSetValueExW: `name`'s value of `key` (the default value for a null or empty name) set to
/// `size` bytes of type `kind`.
///
/// # Safety
///
/// The name is NUL-terminated or null; `data` holds `size` bytes.
#[unsafe(export_name = "f2k_export_RegSetValueExW")]
pub unsafe extern "system" fn reg_set_value_ex_w(
    key: u32,
    name: *const u16,
    _reserved: u32,
    kind: u32,
    data: *const u8,
    size: u32,
) -> u32 {
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    let key = match map(key) {
        Ok(key) => key,
        Err(code) => return code,
    };
    // SAFETY: the caller's string and data, each.
    let name = unsafe { wide_text(name) };
    // SAFETY: as above.
    let Some(data) = (unsafe { caller_bytes(data, size as usize) }) else {
        return ERROR_NOACCESS;
    };
    set_value_w(key, &Counted::new(name), kind, data)
}

/// RegSetValueExA: RegSetValueExW of the name converted, string data converted to Unicode.
///
/// # Safety
///
/// As RegSetValueExW's.
#[unsafe(export_name = "f2k_export_RegSetValueExA")]
pub unsafe extern "system" fn reg_set_value_ex_a(
    key: u32,
    name: *const u8,
    _reserved: u32,
    kind: u32,
    data: *const u8,
    size: u32,
) -> u32 {
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    let key = match map(key) {
        Ok(key) => key,
        Err(code) => return code,
    };
    // SAFETY: the caller's string and data, each.
    let name = unsafe { ansi_text(name) };
    // SAFETY: as above.
    let Some(data) = (unsafe { caller_bytes(data, size as usize) }) else {
        return ERROR_NOACCESS;
    };
    match wide(name) {
        Ok(name) => set_value_a(key, &name.counted(), kind, data),
        Err(code) => code,
    }
}

/// RegDeleteValueW: `name`'s value of `key` deleted — a null or empty name: the key's default
/// value — the names compared case-insensitively. A handle without KEY_SET_VALUE is
/// ERROR_ACCESS_DENIED, a null, bogus or performance handle ERROR_INVALID_HANDLE, a name the key
/// has not ERROR_FILE_NOT_FOUND.
///
/// # Safety
///
/// The name is NUL-terminated or null.
#[unsafe(export_name = "f2k_export_RegDeleteValueW")]
pub unsafe extern "system" fn reg_delete_value_w(key: u32, name: *const u16) -> u32 {
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    let key = match map(key) {
        Ok(key) => key,
        Err(code) => return code,
    };
    // SAFETY: the caller's string.
    let name = unsafe { wide_text(name) };
    code(nt::delete_value_key(key, &Counted::new(name)))
}

/// RegSetValue's core: the default value of `path` below `key` (made with every missing key above
/// it; `key` itself for the empty path) set to the Unicode text `text`, its terminator included.
fn set_default(key: u32, path: &Counted, text: &[u8]) -> u32 {
    let (target, _opened) = if path.is_empty() {
        if key == 0 {
            return ERROR_INVALID_HANDLE;
        }
        match map(key) {
            Ok(target) => (target, None),
            Err(code) => return code,
        }
    } else {
        let mut handle = 0u32;
        let code = create_key(
            key,
            path,
            None,
            0,
            KEY_SET_VALUE,
            false,
            Some(&mut Out::from(&mut handle)),
            None,
        );
        if code != ERROR_SUCCESS {
            return code;
        }
        (handle, Some(Opened(handle)))
    };
    set_value_w(target, &Counted::new(&[]), REG_SZ, text)
}

/// RegSetValueW: the default value of `sub_key` below `key` set to the string, REG_SZ alone
/// (another type is ERROR_INVALID_PARAMETER); the size is the string's own, its terminator
/// counted (the documented cbData is ignored).
///
/// # Safety
///
/// The strings are NUL-terminated (the subkey may be null).
#[unsafe(export_name = "f2k_export_RegSetValueW")]
pub unsafe extern "system" fn reg_set_value_w(
    key: u32,
    sub_key: *const u16,
    kind: u32,
    text: *const u16,
    _size: u32,
) -> u32 {
    if kind != REG_SZ {
        return ERROR_INVALID_PARAMETER;
    }
    // SAFETY: the caller's strings, each.
    let path = unsafe { wide_text(sub_key) };
    // SAFETY: as above.
    let Some(value) = (unsafe { wide_text_bytes(text) }) else {
        return ERROR_NOACCESS;
    };
    set_default(key, &Counted::new(path), value)
}

/// RegSetValueA: RegSetValueW of the name and the string converted.
///
/// # Safety
///
/// As RegSetValueW's.
#[unsafe(export_name = "f2k_export_RegSetValueA")]
pub unsafe extern "system" fn reg_set_value_a(
    key: u32,
    sub_key: *const u8,
    kind: u32,
    text: *const u8,
    _size: u32,
) -> u32 {
    if kind != REG_SZ {
        return ERROR_INVALID_PARAMETER;
    }
    // SAFETY: the caller's strings, each.
    let (path, value) = (unsafe { ansi_text(sub_key) }, unsafe { ansi_text(text) });
    let (path, value) = match (wide(path), wide(value)) {
        (Ok(path), Ok(value)) => (path, value),
        (Err(code), _) | (_, Err(code)) => return code,
    };
    set_default(key, &path.counted(), value.terminated_bytes())
}

/// RegQueryValue's core: the default value of `path` below `key` (`key` itself for the empty
/// path) through `query` (the W or the A form), into `data`, its size `size`'s. A key with no
/// default value answers the empty string (`unit` bytes, its terminator); one of a type other
/// than REG_SZ is ERROR_INVALID_DATA, its data written all the same.
fn query_default(
    key: u32,
    path: &Counted,
    mut data: Option<&mut [u8]>,
    mut size: Option<&mut Out<'_, u32>>,
    unit: u32,
    query: QueryValue,
) -> u32 {
    let (target, _opened) = match subkey(key, path, KEY_QUERY_VALUE) {
        Ok(target) => target,
        Err(code) => return code,
    };
    let mut kind = 0u32;
    let code = query(
        target,
        &Counted::new(&[]),
        Some(&mut Out::from(&mut kind)),
        data.as_deref_mut(),
        size.as_deref_mut(),
    );
    match code {
        ERROR_FILE_NOT_FOUND => {
            if let Some(data) = data {
                if data.len() < unit as usize {
                    give(size, unit);
                    return ERROR_MORE_DATA;
                }
                data[..unit as usize].fill(0);
            }
            give(size, unit);
            ERROR_SUCCESS
        }
        ERROR_SUCCESS if kind != REG_SZ => ERROR_INVALID_DATA,
        code => code,
    }
}

/// A value query's core: RegQueryValueExW's or RegQueryValueExA's.
type QueryValue = fn(
    u32,
    &Counted,
    Option<&mut Out<'_, u32>>,
    Option<&mut [u8]>,
    Option<&mut Out<'_, u32>>,
) -> u32;

/// RegQueryValueW: the default value of `sub_key` below `key` (see `query_default`).
///
/// # Safety
///
/// The subkey is NUL-terminated or null; `data` holds `*size` bytes.
#[unsafe(export_name = "f2k_export_RegQueryValueW")]
pub unsafe extern "system" fn reg_query_value_w(
    key: u32,
    sub_key: *const u16,
    data: *mut u16,
    size: *mut u32,
) -> u32 {
    if !data.is_null() && size.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    // SAFETY: the caller's string, buffer and size, each.
    let path = unsafe { wide_text(sub_key) };
    // SAFETY: as above.
    let (data, mut size) = unsafe { query_buffer(data.cast(), size) };
    query_default(
        key,
        &Counted::new(path),
        data,
        size.as_mut(),
        2,
        query_value_w,
    )
}

/// RegQueryValueA: RegQueryValueW of the name converted, the string in the ANSI code page.
///
/// # Safety
///
/// As RegQueryValueW's.
#[unsafe(export_name = "f2k_export_RegQueryValueA")]
pub unsafe extern "system" fn reg_query_value_a(
    key: u32,
    sub_key: *const u8,
    data: *mut u8,
    size: *mut u32,
) -> u32 {
    if !data.is_null() && size.is_null() {
        return ERROR_INVALID_PARAMETER;
    }
    // SAFETY: the caller's string, buffer and size, each.
    let path = unsafe { ansi_text(sub_key) };
    // SAFETY: as above.
    let (data, mut size) = unsafe { query_buffer(data, size) };
    match wide(path) {
        Ok(path) => query_default(key, &path.counted(), data, size.as_mut(), 1, query_value_a),
        Err(code) => code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RegSetValueExW of data at a null address with a size cannot reach it.
    #[test]
    fn data_out_of_reach_is_no_access() {
        // SAFETY: a null name and data at a null address.
        let code =
            unsafe { reg_set_value_ex_w(0x1234, core::ptr::null(), 0, 4, core::ptr::null(), 4) };
        assert_eq!(code, ERROR_NOACCESS);
    }

    /// RegDeleteValueW checks its handle first: a null one is ERROR_INVALID_HANDLE, a performance
    /// key's too (it has no key to map). A null name is the default value's and reaches the key
    /// services, so only the handle checks are pinned here (the target fixture pins the rest).
    #[test]
    fn delete_value_w_checks_its_handle_first() {
        // SAFETY: the tests' own NUL-terminated name.
        unsafe {
            let name = [b'v' as u16, 0];
            assert_eq!(reg_delete_value_w(0, name.as_ptr()), ERROR_INVALID_HANDLE);
            assert_eq!(
                reg_delete_value_w(0x8000_0004, name.as_ptr()),
                ERROR_INVALID_HANDLE,
                "a performance key has no key"
            );
        }
    }
}
