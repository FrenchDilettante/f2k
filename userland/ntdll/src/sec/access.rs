//! The access-mask comparisons, and the few routines that reach the token services (adjust a
//! privilege, a new security-granted access, the default NP ACL).

use super::*;

// --- Access masks, privileges, and the routines that reach the token services -------------

/// RtlAreAllAccessesGranted: whether `granted` has every bit of `desired`.
#[unsafe(export_name = "f2k_export_RtlAreAllAccessesGranted")]
pub extern "system" fn rtl_are_all_accesses_granted(granted: u32, desired: u32) -> u32 {
    u32::from(!granted & desired == 0)
}

/// RtlAreAnyAccessesGranted: whether `granted` has any bit of `desired`.
#[unsafe(export_name = "f2k_export_RtlAreAnyAccessesGranted")]
pub extern "system" fn rtl_are_any_accesses_granted(granted: u32, desired: u32) -> u32 {
    u32::from(granted & desired != 0)
}

/// The target's RtlAdjustPrivilege, over the token services.
#[cfg(not(test))]
pub(crate) fn adjust_privilege(
    c: Caller,
    privilege: u32,
    enable: u32,
    client: u32,
    was_enabled: *mut u8,
) -> u32 {
    use rtl::nt::access::{TOKEN_ADJUST_PRIVILEGES, TOKEN_QUERY};
    use rtl::sys::nr;
    let access = TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY;
    let mut token = 0u32;
    let status = if client != 0 {
        service(
            nr::NtOpenThreadToken,
            &[CURRENT_THREAD, access, 0, address_mut(&mut token)],
        )
    } else {
        service(
            nr::NtOpenProcessToken,
            &[CURRENT_PROCESS, access, address_mut(&mut token)],
        )
    };
    if status != STATUS_SUCCESS {
        return status;
    }
    // A TOKEN_PRIVILEGES with one entry: count, LUID, attributes.
    let mut new = [0u8; 16];
    c.set_dword(new.as_mut_ptr(), 1);
    new[4..8].copy_from_slice(&privilege.to_le_bytes());
    c.set_dword(
        new.as_mut_ptr().wrapping_add(12),
        if enable != 0 { SE_PRIVILEGE_ENABLED } else { 0 },
    );
    let mut old = [0u8; 16];
    let mut length = 0u32;
    let mut status = service(
        nr::NtAdjustPrivilegesToken,
        &[
            token,
            0,
            address(&new),
            16,
            address_mut(&mut old),
            address_mut(&mut length),
        ],
    );
    service(nr::NtClose, &[token]);
    if status == STATUS_NOT_ALL_ASSIGNED {
        status = STATUS_PRIVILEGE_NOT_HELD;
    }
    if status == STATUS_SUCCESS {
        let was = if c.dword(old.as_ptr()) == 0 {
            enable != 0
        } else {
            c.dword(old.as_ptr().wrapping_add(12)) & SE_PRIVILEGE_ENABLED != 0
        };
        // WasEnabled is a BOOLEAN: one byte, as Windows 2000 writes it (a dword would overwrite
        // the caller's next three bytes).
        c.write(was_enabled.cast(), u8::from(was));
    }
    status
}

/// The tests have no kernel: the token-touching routines are not exercised there.
#[cfg(test)]
pub(crate) fn adjust_privilege(_: Caller, _: u32, _: u32, _: u32, _: *mut u8) -> u32 {
    unimplemented!("no system services on the host")
}

/// RtlAdjustPrivilege: enable or disable `privilege` in the thread's or the process's token,
/// whether it was enabled out.
///
/// # Safety
///
/// Its pointers are the caller's, as the API has them (see [`Caller::new`]).
#[unsafe(export_name = "f2k_export_RtlAdjustPrivilege")]
pub unsafe extern "system" fn rtl_adjust_privilege(
    privilege: u32,
    enable: u32,
    client: u32,
    was_enabled: *mut u8,
) -> u32 {
    // SAFETY: the caller's structures and out parameters (the function's contract).
    let c = unsafe { Caller::new() };
    adjust_privilege(c, privilege, enable, client, was_enabled)
}

/// The target's RtlNewSecurityGrantedAccess, over the token services.
#[cfg(not(test))]
pub(crate) fn new_security_granted_access(
    c: Caller,
    desired: u32,
    privileges: *mut u8,
    length: *mut u32,
    token: u32,
    mapping: *const GenericMapping,
    remaining: *mut u32,
) -> u32 {
    use rtl::nt::access::{GENERIC_ALL, GENERIC_EXECUTE, GENERIC_READ, GENERIC_WRITE, TOKEN_QUERY};
    use rtl::sys::nr;
    let (token, passed) = if token != 0 {
        (token, true)
    } else {
        let mut handle = 0u32;
        let status = service(
            nr::NtOpenThreadToken,
            &[CURRENT_THREAD, TOKEN_QUERY, 1, address_mut(&mut handle)],
        );
        if status != STATUS_SUCCESS {
            return status;
        }
        (handle, false)
    };
    let mut desired = desired;
    if !mapping.is_null() {
        let map: GenericMapping = c.read(mapping.cast());
        if desired & GENERIC_READ != 0 {
            desired |= map.generic_read;
        }
        if desired & GENERIC_WRITE != 0 {
            desired |= map.generic_write;
        }
        if desired & GENERIC_EXECUTE != 0 {
            desired |= map.generic_execute;
        }
        if desired & GENERIC_ALL != 0 {
            desired |= map.generic_all;
        }
        desired &= !(GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL);
    }
    c.write(remaining.cast(), desired);
    let mut result = 0u32;
    if desired & ACCESS_SYSTEM_SECURITY != 0 {
        // A PRIVILEGE_SET asking for SeSecurityPrivilege.
        let mut request = [0u8; 20];
        c.set_dword(request.as_mut_ptr(), 1);
        c.set_dword(
            request.as_mut_ptr().wrapping_add(4),
            PRIVILEGE_SET_ALL_NECESSARY,
        );
        request[8..12].copy_from_slice(&SE_SECURITY_PRIVILEGE.to_le_bytes());
        let status = service(
            nr::NtPrivilegeCheck,
            &[token, address(&request), address_mut(&mut result)],
        );
        if !passed {
            service(nr::NtClose, &[token]);
        }
        if status != STATUS_SUCCESS {
            return status;
        }
        if result == 0 {
            return STATUS_PRIVILEGE_NOT_HELD;
        }
        desired &= !ACCESS_SYSTEM_SECURITY;
        c.write(remaining.cast(), desired);
    } else if !passed {
        service(nr::NtClose, &[token]);
    }
    if 16 > c.read::<u32>(length.cast()) {
        c.write(length.cast(), 16u32);
        return STATUS_BUFFER_TOO_SMALL;
    }
    // The caller's PRIVILEGE_SET holds 16 bytes.
    c.set_dword(privileges, u32::from(result != 0));
    if result != 0 {
        c.set_dword(privileges.wrapping_add(8), SE_SECURITY_PRIVILEGE);
        c.set_dword(privileges.wrapping_add(12), SE_PRIVILEGE_USED_FOR_ACCESS);
    }
    STATUS_SUCCESS
}

/// The tests have no kernel: the token-touching routines are not exercised there.
#[cfg(test)]
pub(crate) fn new_security_granted_access(
    _: Caller,
    _: u32,
    _: *mut u8,
    _: *mut u32,
    _: u32,
    _: *const GenericMapping,
    _: *mut u32,
) -> u32 {
    unimplemented!("no system services on the host")
}

/// RtlNewSecurityGrantedAccess: the access a create may grant, the privilege set used out.
///
/// # Safety
///
/// Its pointers are the caller's, as the API has them (see [`Caller::new`]).
#[unsafe(export_name = "f2k_export_RtlNewSecurityGrantedAccess")]
pub unsafe extern "system" fn rtl_new_security_granted_access(
    desired: u32,
    privileges: *mut u8,
    length: *mut u32,
    token: u32,
    mapping: *const GenericMapping,
    remaining: *mut u32,
) -> u32 {
    // SAFETY: the caller's structures and out parameters (the function's contract).
    let c = unsafe { Caller::new() };
    new_security_granted_access(c, desired, privileges, length, token, mapping, remaining)
}

/// The target's RtlDefaultNpAcl, over the token services: the default named-pipe ACL (SYSTEM,
/// Administrators and the token's owner: all; Everyone: read).
#[cfg(not(test))]
pub(crate) fn default_np_acl(c: Caller, acl_out: *mut *mut u8) -> u32 {
    use rtl::nt::access::{GENERIC_ALL, GENERIC_READ, TOKEN_QUERY};
    use rtl::sys::nr;
    c.write(acl_out.cast(), core::ptr::null_mut::<u8>());
    let mut token = 0u32;
    let mut status = service(
        nr::NtOpenThreadToken,
        &[CURRENT_THREAD, TOKEN_QUERY, 1, address_mut(&mut token)],
    );
    if status == STATUS_NO_TOKEN {
        status = service(
            nr::NtOpenProcessToken,
            &[CURRENT_PROCESS, TOKEN_QUERY, address_mut(&mut token)],
        );
    }
    if status != STATUS_SUCCESS {
        return status;
    }
    let mut returned = 0u32;
    status = service(
        nr::NtQueryInformationToken,
        &[token, TOKEN_OWNER, 0, 0, address_mut(&mut returned)],
    );
    if status == STATUS_BUFFER_TOO_SMALL {
        let Some(owner_block) = heap_alloc(returned as usize) else {
            service(nr::NtClose, &[token]);
            return STATUS_NO_MEMORY;
        };
        status = service(
            nr::NtQueryInformationToken,
            &[
                token,
                TOKEN_OWNER,
                owner_block as u32,
                returned,
                address_mut(&mut returned),
            ],
        );
        if status == STATUS_SUCCESS {
            // The block holds the TOKEN_OWNER.
            let owner = c.read::<usize>(owner_block as *const u8);
            let owner_len = c.sid_len(owner as *const u8);
            let acl_size = 8 + 3 * 12 + owner_len + 16;
            if let Some(acl) = heap_alloc(acl_size) {
                let acl = acl as *mut u8;
                // SAFETY: the block is the ACL the descriptor's out parameter carries, ours.
                unsafe { rtl_create_acl(acl, acl_size as u32, ACL_REVISION) };
                let mut sid = [0u8; 16];
                let sid = sid.as_mut_ptr();
                // SAFETY: our SID buffer, of 16 bytes, and the authorities' six.
                let init = |authority: &[u8; 6], count| unsafe {
                    rtl_initialize_sid(sid, authority.as_ptr(), count)
                };
                // SAFETY: our ACL, and our SID or the token's owner's.
                let allow =
                    |mask, sid| unsafe { rtl_add_access_allowed_ace(acl, ACL_REVISION, mask, sid) };
                init(&NT_AUTHORITY, 1);
                c.set_dword(sid.wrapping_add(8), SECURITY_LOCAL_SYSTEM_RID);
                allow(GENERIC_ALL, sid);
                init(&NT_AUTHORITY, 2);
                c.set_dword(sid.wrapping_add(8), SECURITY_BUILTIN_DOMAIN_RID);
                c.set_dword(sid.wrapping_add(12), DOMAIN_ALIAS_RID_ADMINS);
                allow(GENERIC_ALL, sid);
                allow(GENERIC_ALL, owner as *mut u8);
                init(&WORLD_AUTHORITY, 1);
                c.set_dword(sid.wrapping_add(8), SECURITY_WORLD_RID);
                allow(GENERIC_READ, sid);
                c.write(acl_out.cast(), acl);
            } else {
                status = STATUS_NO_MEMORY;
            }
        }
        heap_free(owner_block);
    }
    service(nr::NtClose, &[token]);
    if status != STATUS_SUCCESS {
        let made: *mut u8 = c.read(acl_out.cast());
        if !made.is_null() {
            heap_free(made as usize);
            c.write(acl_out.cast(), core::ptr::null_mut::<u8>());
        }
    }
    status
}

/// The tests have no kernel: the token-touching routines are not exercised there.
#[cfg(test)]
pub(crate) fn default_np_acl(_: Caller, _: *mut *mut u8) -> u32 {
    unimplemented!("no system services on the host")
}

/// RtlDefaultNpAcl: the default named-pipe ACL in a heap block, its address out.
///
/// # Safety
///
/// Its pointers are the caller's, as the API has them (see [`Caller::new`]).
#[unsafe(export_name = "f2k_export_RtlDefaultNpAcl")]
pub unsafe extern "system" fn rtl_default_np_acl(acl_out: *mut *mut u8) -> u32 {
    // SAFETY: the caller's structures and out parameters (the function's contract).
    let c = unsafe { Caller::new() };
    default_np_acl(c, acl_out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sec::test_support::*;

    #[test]
    fn access_masks_compare() {
        assert_eq!(rtl_are_all_accesses_granted(0xF0, 0x10), 1);
        assert_eq!(rtl_are_all_accesses_granted(0xF0, 0x100), 0);
        assert_eq!(rtl_are_any_accesses_granted(0xF0, 0x100), 0);
        assert_eq!(rtl_are_any_accesses_granted(0xF0, 0x10), 1);
    }
}
