//! The registry calls that close, make, open and delete keys: RegCloseKey, RegCreateKeyEx,
//! RegCreateKey, RegOpenKeyEx, RegOpenKey and RegDeleteKey, W and A, as Windows 2000's advapi32
//! runs them over the shared core ([super]).

use rtl::edge::In;
use rtl::nt::access::KEY_ALL_ACCESS;

use super::*;

// --- The exports ---------------------------------------------------------------------------------

/// RegCloseKey: the handle closed; a predefined key's kept handle closed (the next use opens it
/// again).
#[unsafe(export_name = "f2k_export_RegCloseKey")]
pub extern "system" fn reg_close_key(key: u32) -> u32 {
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    if let Some(index) = predefined(key) {
        let kept = PREDEFINED[index].swap(0, Ordering::AcqRel);
        if kept != 0 {
            let _ = nt::close(kept);
        }
        return ERROR_SUCCESS;
    }
    code(nt::close(key))
}

/// RegFlushKey: the key `key` flushed to its backing store — the registry lives in memory, so a
/// live key is done. The performance keys stand for no key: a no-op success. A null handle is
/// ERROR_INVALID_HANDLE, a bogus or closed one the service's.
#[unsafe(export_name = "f2k_export_RegFlushKey")]
pub extern "system" fn reg_flush_key(key: u32) -> u32 {
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    if is_performance_key(key) {
        return ERROR_SUCCESS;
    }
    match map(key) {
        Ok(root) => code(nt::flush_key(root)),
        Err(code) => code,
    }
}

/// RegCreateKeyExW: the key `sub_key` names below `key`, made with every missing key above it,
/// opened when it exists; the handle (NULL on a failure) and, when asked, the disposition.
///
/// # Safety
///
/// The strings are NUL-terminated (the class may be null); the security attributes readable or
/// null; the out parameters writable or null.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_RegCreateKeyExW")]
pub unsafe extern "system" fn reg_create_key_ex_w(
    key: u32,
    sub_key: *const u16,
    _reserved: u32,
    class: *const u16,
    options: u32,
    access: u32,
    security: *const SecurityAttributes,
    result: *mut u32,
    disposition: *mut u32,
) -> u32 {
    // SAFETY: the caller's strings (each), structure and out parameters.
    let (path, class_units) = (unsafe { wide_text(sub_key) }, unsafe { wide_text(class) });
    // SAFETY: as above.
    let (inherit, mut result, mut disposition) = unsafe { places(security, result, disposition) };
    let class_name = Counted::new(class_units);
    create_key(
        key,
        &Counted::new(path),
        (!class.is_null()).then_some(&class_name),
        options,
        access,
        inherit,
        result.as_mut(),
        disposition.as_mut(),
    )
}

/// RegCreateKeyExA: RegCreateKeyExW of the names converted.
///
/// # Safety
///
/// As RegCreateKeyExW's.
#[allow(clippy::too_many_arguments)]
#[unsafe(export_name = "f2k_export_RegCreateKeyExA")]
pub unsafe extern "system" fn reg_create_key_ex_a(
    key: u32,
    sub_key: *const u8,
    _reserved: u32,
    class: *const u8,
    options: u32,
    access: u32,
    security: *const SecurityAttributes,
    result: *mut u32,
    disposition: *mut u32,
) -> u32 {
    // SAFETY: the caller's strings (each), structure and out parameters.
    let (path, class_text) = (unsafe { ansi_text(sub_key) }, unsafe { ansi_text(class) });
    // SAFETY: as above.
    let (inherit, mut result, mut disposition) = unsafe { places(security, result, disposition) };
    let (path, class_name) = match (wide(path), wide(class_text)) {
        (Ok(path), Ok(class)) => (path, class),
        (Err(code), _) | (_, Err(code)) => return code,
    };
    let class_name = class_name.counted();
    create_key(
        key,
        &path.counted(),
        (!class.is_null()).then_some(&class_name),
        options,
        access,
        inherit,
        result.as_mut(),
        disposition.as_mut(),
    )
}

/// RegCreateKeyA: RegCreateKeyExA with every right the key allows, no class, no security
/// attributes and no disposition — the key `sub_key` names below `key` (a null or empty one:
/// `key` itself), the handle written to `result`, NULL on a failure.
///
/// # Safety
///
/// The subkey is NUL-terminated or null; `result` is the address of the handle place, a null one
/// faulting the caller when the call writes it, as on the platform.
#[unsafe(export_name = "f2k_export_RegCreateKeyA")]
pub unsafe extern "system" fn reg_create_key_a(
    key: u32,
    sub_key: *const u8,
    result: *mut u32,
) -> u32 {
    // SAFETY: the caller's string.
    let path = unsafe { ansi_text(sub_key) };
    let path = match wide(path) {
        Ok(path) => path,
        Err(code) => return code,
    };
    // SAFETY: the caller's result place: a null one faults the caller when the call writes it.
    let mut result = unsafe { Out::new(result) };
    create_key(
        key,
        &path.counted(),
        None,
        0,
        KEY_ALL_ACCESS,
        false,
        Some(&mut result),
        None,
    )
}

/// RegCreateKeyW: the key `sub_key` names below `key`, made with every missing key above it and
/// opened when it exists, with every right the key allows and no class — the Win 3.1 wrapper over
/// the create, with its own rules: a null subkey is ERROR_BADKEY (an empty one names `key`
/// itself), a performance key as the root is ERROR_INVALID_HANDLE, a name past the key-name limit
/// is ERROR_INVALID_PARAMETER (not the Ex calls' ERROR_MORE_DATA), and the result is written
/// (NULL) before the key is made.
///
/// # Safety
///
/// The subkey is NUL-terminated or null; `result` is the address of the handle place, a null one
/// faulting the caller when the call writes it, before any key is made, as on the platform.
#[unsafe(export_name = "f2k_export_RegCreateKeyW")]
pub unsafe extern "system" fn reg_create_key_w(
    key: u32,
    sub_key: *const u16,
    result: *mut u32,
) -> u32 {
    if is_performance_key(key) {
        return ERROR_INVALID_HANDLE;
    }
    if sub_key.is_null() {
        return ERROR_BADKEY;
    }
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    // SAFETY: the caller's string, non-null here.
    let path = unsafe { wide_text(sub_key) };
    // SAFETY: the caller's result place: a null one faults the caller when the call writes it.
    let mut result = unsafe { Out::new(result) };
    create_key_w31(key, &Counted::new(path), &mut result)
}

/// RegCreateKeyW's core over the shared pieces ([super]): the root mapped, the result zeroed
/// before anything is made (a place the caller cannot reach faults first, and no key is left
/// behind), the name checked, then the create.
fn create_key_w31(key: u32, path: &Counted, result: &mut Out<'_, u32>) -> u32 {
    let root = match map(key) {
        Ok(root) => root,
        Err(code) => return code,
    };
    result.set(0);
    if !names_fit(path) {
        return ERROR_INVALID_PARAMETER;
    }
    let created = match nt::create_key(&attributes(root, path, false), MAXIMUM_ALLOWED, None, 0) {
        Err(NtStatus(STATUS_OBJECT_NAME_NOT_FOUND)) => {
            create_levels(root, path, None, 0, MAXIMUM_ALLOWED, false)
        }
        created => created,
    };
    match created {
        Ok((handle, _)) => {
            result.set(handle);
            ERROR_SUCCESS
        }
        Err(status) => error(status),
    }
}

/// RegCreateKeyEx's places besides its strings: whether the caller's SECURITY_ATTRIBUTES (none
/// for null) has the handle inherited, read now; the result and the disposition.
///
/// # Safety
///
/// `security` is null or readable (at any alignment); the out parameters writable or null.
unsafe fn places<'a>(
    security: *const SecurityAttributes,
    result: *mut u32,
    disposition: *mut u32,
) -> (bool, Option<Out<'a, u32>>, Option<Out<'a, u32>>) {
    // SAFETY: the caller's contract, the structure read unaligned.
    let security = unsafe { In::optional(security) };
    // SAFETY: the caller's contract, each place.
    let place = |at| unsafe { Out::optional(at) };
    let inherit = security.is_some_and(|security| security.read().inherit_handle != 0);
    (inherit, place(result), place(disposition))
}

/// RegOpenKeyExW: the key `sub_key` names below `key` (a new handle to `key`'s own key for none);
/// the handle, NULL on a failure.
///
/// # Safety
///
/// The string is NUL-terminated or null; the result writable or null.
#[unsafe(export_name = "f2k_export_RegOpenKeyExW")]
pub unsafe extern "system" fn reg_open_key_ex_w(
    key: u32,
    sub_key: *const u16,
    _options: u32,
    access: u32,
    result: *mut u32,
) -> u32 {
    // SAFETY: the caller's string and out parameter, each.
    let path = unsafe { wide_text(sub_key) };
    // SAFETY: as above.
    let mut result = unsafe { Out::optional(result) };
    open_key(key, &Counted::new(path), access, result.as_mut())
}

/// RegOpenKeyExA: RegOpenKeyExW of the name converted.
///
/// # Safety
///
/// As RegOpenKeyExW's.
#[unsafe(export_name = "f2k_export_RegOpenKeyExA")]
pub unsafe extern "system" fn reg_open_key_ex_a(
    key: u32,
    sub_key: *const u8,
    _options: u32,
    access: u32,
    result: *mut u32,
) -> u32 {
    // SAFETY: the caller's string and out parameter, each.
    let path = unsafe { ansi_text(sub_key) };
    // SAFETY: as above.
    let mut result = unsafe { Out::optional(result) };
    match wide(path) {
        Ok(path) => open_key(key, &path.counted(), access, result.as_mut()),
        Err(code) => code,
    }
}

/// RegOpenKey's answer for no subkey (a null or empty name): `key` itself, the same handle.
fn open_key_itself(key: u32, result: Option<&mut Out<'_, u32>>) -> u32 {
    if key == 0 {
        return ERROR_INVALID_HANDLE;
    }
    give(result, key);
    ERROR_SUCCESS
}

/// RegOpenKeyW: RegOpenKeyExW with every right the key allows; for no subkey, `key` itself.
///
/// # Safety
///
/// As RegOpenKeyExW's.
#[unsafe(export_name = "f2k_export_RegOpenKeyW")]
pub unsafe extern "system" fn reg_open_key_w(
    key: u32,
    sub_key: *const u16,
    result: *mut u32,
) -> u32 {
    // SAFETY: the caller's string and out parameter, each.
    let path = unsafe { wide_text(sub_key) };
    // SAFETY: as above.
    let mut result = unsafe { Out::optional(result) };
    if path.is_empty() {
        return open_key_itself(key, result.as_mut());
    }
    open_key(key, &Counted::new(path), MAXIMUM_ALLOWED, result.as_mut())
}

/// RegOpenKeyA: RegOpenKeyW of the name converted.
///
/// # Safety
///
/// As RegOpenKeyExW's.
#[unsafe(export_name = "f2k_export_RegOpenKeyA")]
pub unsafe extern "system" fn reg_open_key_a(
    key: u32,
    sub_key: *const u8,
    result: *mut u32,
) -> u32 {
    // SAFETY: the caller's string and out parameter, each.
    let path = unsafe { ansi_text(sub_key) };
    // SAFETY: as above.
    let mut result = unsafe { Out::optional(result) };
    let path = match wide(path) {
        Ok(path) => path,
        Err(code) => return code,
    };
    let path = path.counted();
    if path.is_empty() {
        return open_key_itself(key, result.as_mut());
    }
    open_key(key, &path, MAXIMUM_ALLOWED, result.as_mut())
}

/// RegDeleteKeyW: the key `sub_key` names below `key` deleted (ERROR_ACCESS_DENIED for one with
/// subkeys); its handles stay open, answering ERROR_KEY_DELETED.
///
/// # Safety
///
/// The string is NUL-terminated.
#[unsafe(export_name = "f2k_export_RegDeleteKeyW")]
pub unsafe extern "system" fn reg_delete_key_w(key: u32, sub_key: *const u16) -> u32 {
    // SAFETY: the caller's string.
    delete_key(key, &Counted::new(unsafe { wide_text(sub_key) }))
}

/// RegDeleteKeyA: RegDeleteKeyW of the name converted.
///
/// # Safety
///
/// As RegDeleteKeyW's.
#[unsafe(export_name = "f2k_export_RegDeleteKeyA")]
pub unsafe extern "system" fn reg_delete_key_a(key: u32, sub_key: *const u8) -> u32 {
    // SAFETY: the caller's string.
    match wide(unsafe { ansi_text(sub_key) }) {
        Ok(path) => delete_key(key, &path.counted()),
        Err(code) => code,
    }
}

/// RegConnectRegistryW: a connection to the predefined handle `key` on the machine `machine`
/// names. A null or empty machine name is the local machine: the handle echoed back unvalidated
/// (even a bogus one or a performance key's), success. A named machine goes to the network
/// protocol binders F2K does not have: ERROR_BAD_NETPATH.
///
/// # Safety
///
/// The machine name is NUL-terminated or null; `result` is the address of the handle place, a null
/// one faulting the caller when the call writes it, as on the platform.
#[unsafe(export_name = "f2k_export_RegConnectRegistryW")]
pub unsafe extern "system" fn reg_connect_registry_w(
    machine: *const u16,
    key: u32,
    result: *mut u32,
) -> u32 {
    // SAFETY: the caller's string.
    let machine = unsafe { wide_text(machine) };
    if !machine.is_empty() {
        return ERROR_BAD_NETPATH;
    }
    // SAFETY: the caller's result place: a null one faults the caller when the call writes it.
    let mut result = unsafe { Out::new(result) };
    result.set(key);
    ERROR_SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{reg_query_value_ex_w, reg_set_value_w};

    /// RegCreateKeyW checks its arguments before anything else: a performance key as the root is
    /// ERROR_INVALID_HANDLE, a null subkey ERROR_BADKEY (an empty one is not: it names the root
    /// itself, as the target fixture pins), a null root ERROR_INVALID_HANDLE — each leaving the
    /// result alone. A name past the 255-unit limit is ERROR_INVALID_PARAMETER with the result
    /// already zeroed (written before the name is checked); a name at the limit passes the check
    /// (the host's key services then answer what they answer).
    #[test]
    fn create_key_w_checks_its_arguments_first() {
        // SAFETY: the tests' own NUL-terminated names and result place.
        unsafe {
            let mut result = 0x00F2_F2F0u32;
            let mut name = [b'k' as u16; 301];
            name[300] = 0;
            for root in [0x8000_0004u32, 0x8000_0050, 0x8000_0060] {
                assert_eq!(
                    reg_create_key_w(root, name.as_ptr(), &mut result),
                    ERROR_INVALID_HANDLE,
                    "a performance key as the root"
                );
            }
            assert_eq!(
                reg_create_key_w(0x8000_0001, core::ptr::null(), &mut result),
                ERROR_BADKEY,
                "a null subkey"
            );
            assert_eq!(
                reg_create_key_w(0, name.as_ptr(), &mut result),
                ERROR_INVALID_HANDLE,
                "a null root"
            );
            assert_eq!(
                result, 0x00F2_F2F0,
                "the early returns leave the result alone"
            );
            // A root that is no predefined key passes the map, so the name check is reached.
            assert_eq!(
                reg_create_key_w(0x1234, name.as_ptr(), &mut result),
                ERROR_INVALID_PARAMETER,
                "a 300-unit name"
            );
            assert_eq!(
                result, 0,
                "the result is written before the name is checked"
            );
            name[255] = 0;
            assert_ne!(
                reg_create_key_w(0x1234, name.as_ptr(), &mut result),
                ERROR_INVALID_PARAMETER,
                "a 255-unit name fits"
            );
        }
    }

    /// RegFlushKey: a null handle is ERROR_INVALID_HANDLE; the performance keys are a no-op
    /// success, answered before the root is looked at (a performance key has no key to map).
    #[test]
    fn flush_key_performance_roots_are_a_no_op() {
        assert_eq!(reg_flush_key(0), ERROR_INVALID_HANDLE);
        for root in [0x8000_0004u32, 0x8000_0050, 0x8000_0060] {
            assert_eq!(reg_flush_key(root), ERROR_SUCCESS, "a performance key");
        }
    }

    /// RegConnectRegistryW's local path: a null or empty machine name echoes the handle back
    /// unvalidated — a predefined key, a performance key, a bogus handle — and a named machine is
    /// ERROR_BAD_NETPATH (the network binders F2K does not have).
    #[test]
    fn connect_registry_w_echoes_the_handle_back() {
        // SAFETY: the tests' own NUL-terminated machine names and result place.
        unsafe {
            let mut result = 0u32;
            assert_eq!(
                reg_connect_registry_w(core::ptr::null(), 0x8000_0002, &mut result),
                ERROR_SUCCESS
            );
            assert_eq!(result, 0x8000_0002, "a null machine name echoes HKLM");
            let empty = [0u16];
            for key in [0x8000_0001u32, 0x8000_0004, 0x7FFF_FFFC] {
                assert_eq!(
                    reg_connect_registry_w(empty.as_ptr(), key, &mut result),
                    ERROR_SUCCESS
                );
                assert_eq!(
                    result, key,
                    "an empty machine name echoes the handle unvalidated"
                );
            }
            let named = [b'\\' as u16, b'\\' as u16, b'x' as u16, 0];
            assert_eq!(
                reg_connect_registry_w(named.as_ptr(), 0x8000_0002, &mut result),
                ERROR_BAD_NETPATH,
                "a named machine"
            );
        }
    }

    /// The calls check their arguments first.
    #[test]
    fn the_calls_check_their_arguments_first() {
        let mut data = [0u8; 4];
        // SAFETY: the tests' own buffers.
        unsafe {
            assert_eq!(
                reg_query_value_ex_w(
                    0x8000_0001,
                    core::ptr::null(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    data.as_mut_ptr(),
                    core::ptr::null_mut()
                ),
                ERROR_INVALID_PARAMETER,
                "data without a size"
            );
            assert_eq!(reg_close_key(0), ERROR_INVALID_HANDLE);
            assert_eq!(
                reg_close_key(0x8000_0002),
                ERROR_SUCCESS,
                "a predefined key closes"
            );
            assert_eq!(
                reg_set_value_w(0x8000_0001, core::ptr::null(), 4, [0u16].as_ptr(), 0),
                ERROR_INVALID_PARAMETER,
                "RegSetValue takes REG_SZ alone"
            );
            let mut result = 0x00F2_F2F0u32;
            assert_eq!(
                reg_open_key_ex_w(0, [0u16].as_ptr(), 0, 0, &mut result),
                ERROR_INVALID_HANDLE
            );
            assert_eq!(result, 0x00F2_F2F0, "a null key leaves the result alone");
            assert_eq!(
                reg_open_key_w(0x1234, core::ptr::null(), &mut result),
                ERROR_SUCCESS
            );
            assert_eq!(result, 0x1234, "no subkey: the same handle");
        }
    }

    /// A key name past the 255-unit limit is ERROR_MORE_DATA, the result left NULL; a name at the
    /// limit, in a nested path or with a trailing separator, passes the check (the host's key
    /// services then answer what they answer).
    #[test]
    fn a_too_long_key_name_is_more_data() {
        // SAFETY: the tests' own NUL-terminated names and result place.
        unsafe {
            let mut name = [b'k'; 301];
            name[300] = 0;
            let mut result = 0x00F2_F2F0u32;
            assert_eq!(
                reg_create_key_a(0x1234, name.as_ptr(), &mut result),
                ERROR_MORE_DATA,
                "a 300-char name"
            );
            assert_eq!(result, 0, "the result is left NULL");
            // A too-long name on the way of a nested path.
            let mut nested = [b'b'; 300];
            nested[0] = b'a';
            nested[1] = b'\\';
            nested[299] = 0;
            assert_eq!(
                reg_create_key_a(0x1234, nested.as_ptr(), &mut result),
                ERROR_MORE_DATA,
                "a 295-char name mid-path"
            );
            // A 255-char name, alone and with a trailing separator.
            name[255] = 0;
            assert_ne!(
                reg_create_key_a(0x1234, name.as_ptr(), &mut result),
                ERROR_MORE_DATA,
                "a 255-char name fits"
            );
            let mut trailing = [b'k'; 257];
            trailing[255] = b'\\';
            trailing[256] = 0;
            assert_ne!(
                reg_create_key_a(0x1234, trailing.as_ptr(), &mut result),
                ERROR_MORE_DATA,
                "a 255-char name with a trailing backslash fits"
            );
            assert!(names_fit(&Counted::new(&[])), "the empty path fits");
        }
    }
}
