//! The policy and group-policy exports: all no-ops or refusals, as F2K has no group policy —
//! GetProfileType writes a local-profile flag, RefreshPolicy and the critical section succeed,
//! the GPO list calls refuse, and the notifications and frees succeed.

use rtl::winerror::*;

use crate::fail;

/// The policy critical section's handle: the marker's address, a non-null value.
static SECTION_MARKER: u8 = 0;

/// GetProfileType: the profile type flags. The stub's profiles are local, so it writes a nonzero
/// flag; a null out pointer refuses with ERROR_INVALID_PARAMETER.
///
/// # Safety
///
/// `pdw_flags` is writable or null.
#[unsafe(export_name = "f2k_export_GetProfileType")]
pub unsafe extern "system" fn get_profile_type(pdw_flags: *mut u32) -> u32 {
    if pdw_flags.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the caller's out parameter, the contract.
    unsafe { *pdw_flags = 1 };
    1
}

/// RefreshPolicy: refresh the group policy. F2K has no group policy, so it succeeds as a no-op.
///
/// # Safety
///
/// No pointers.
#[unsafe(export_name = "f2k_export_RefreshPolicy")]
pub unsafe extern "system" fn refresh_policy(_b_machine: u32) -> u32 {
    1
}

/// EnterCriticalPolicySection: enter the policy critical section, returning its handle (a non-null
/// marker).
///
/// # Safety
///
/// No pointers.
#[unsafe(export_name = "f2k_export_EnterCriticalPolicySection")]
pub unsafe extern "system" fn enter_critical_policy_section(_b_machine: u32) -> u32 {
    core::ptr::addr_of!(SECTION_MARKER) as u32
}

/// LeaveCriticalPolicySection: leave the section. A null handle refuses with
/// ERROR_INVALID_PARAMETER.
///
/// # Safety
///
/// No pointers.
#[unsafe(export_name = "f2k_export_LeaveCriticalPolicySection")]
pub unsafe extern "system" fn leave_critical_policy_section(h_section: u32) -> u32 {
    if h_section == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    1
}

/// GetGPOListA: the group policy objects applying to the token's user. F2K has no group policy,
/// so the call refuses with ERROR_INVALID_PARAMETER, whether or not it was given a list to fill.
///
/// # Safety
///
/// The strings are NUL-terminated or null; `pp_gpo_list` is writable or null.
#[unsafe(export_name = "f2k_export_GetGPOListA")]
pub unsafe extern "system" fn get_gpo_list_a(
    _h_token: u32,
    _lp_server: *const u8,
    _lp_name: *const u8,
    _lp_dn: *const u8,
    _dw_flags: u32,
    _pp_gpo_list: *mut *mut u8,
) -> u32 {
    fail(ERROR_INVALID_PARAMETER)
}

/// GetGPOListW: as the A call, wide strings.
///
/// # Safety
///
/// As GetGPOListA's, wide.
#[unsafe(export_name = "f2k_export_GetGPOListW")]
pub unsafe extern "system" fn get_gpo_list_w(
    _h_token: u32,
    _lp_server: *const u16,
    _lp_name: *const u16,
    _lp_dn: *const u16,
    _dw_flags: u32,
    _pp_gpo_list: *mut *mut u8,
) -> u32 {
    fail(ERROR_INVALID_PARAMETER)
}

/// FreeGPOListA: free a GPO list. Always succeeds (a null list included).
///
/// # Safety
///
/// `p_gpo_list` is a list the call returned, or any pointer.
#[unsafe(export_name = "f2k_export_FreeGPOListA")]
pub unsafe extern "system" fn free_gpo_list_a(_p_gpo_list: *mut u8) -> u32 {
    1
}

/// FreeGPOListW: as the A call.
///
/// # Safety
///
/// As FreeGPOListA's.
#[unsafe(export_name = "f2k_export_FreeGPOListW")]
pub unsafe extern "system" fn free_gpo_list_w(_p_gpo_list: *mut u8) -> u32 {
    1
}

/// GetAppliedGPOListA: the GPOs applied to the user. F2K applies none, so it answers
/// ERROR_INVALID_PARAMETER as its return value.
///
/// # Safety
///
/// The string is NUL-terminated or null; the pointers are caller memory or null.
#[unsafe(export_name = "f2k_export_GetAppliedGPOListA")]
pub unsafe extern "system" fn get_applied_gpo_list_a(
    _dw_flags: u32,
    _lp_dn: *const u8,
    _p_sd: *mut u8,
    _p_gpo_list: *mut u8,
    _pp_applied: *mut *mut u8,
) -> u32 {
    ERROR_INVALID_PARAMETER
}

/// GetAppliedGPOListW: as the A call, wide string.
///
/// # Safety
///
/// As GetAppliedGPOListA's, wide.
#[unsafe(export_name = "f2k_export_GetAppliedGPOListW")]
pub unsafe extern "system" fn get_applied_gpo_list_w(
    _dw_flags: u32,
    _lp_dn: *const u16,
    _p_sd: *mut u8,
    _p_gpo_list: *mut u8,
    _pp_applied: *mut *mut u8,
) -> u32 {
    ERROR_INVALID_PARAMETER
}

/// ProcessGroupPolicyCompleted: the completion of a GPO's processing. F2K has none, so it answers
/// ERROR_INVALID_PARAMETER as its return value.
///
/// # Safety
///
/// The pointers are caller memory or null.
#[unsafe(export_name = "f2k_export_ProcessGroupPolicyCompleted")]
pub unsafe extern "system" fn process_group_policy_completed(
    _p_gpo_list: *mut u8,
    _h_event: *mut u8,
    _dw_status: u32,
) -> u32 {
    ERROR_INVALID_PARAMETER
}

/// RegisterGPNotification: register for group-policy change notifications. A no-op that succeeds,
/// a null event included.
///
/// # Safety
///
/// No pointers read.
#[unsafe(export_name = "f2k_export_RegisterGPNotification")]
pub unsafe extern "system" fn register_gp_notification(_h_event: u32, _b_machine: u32) -> u32 {
    1
}

/// UnregisterGPNotification: unregister. A no-op that succeeds, a null event included.
///
/// # Safety
///
/// No pointers read.
#[unsafe(export_name = "f2k_export_UnregisterGPNotification")]
pub unsafe extern "system" fn unregister_gp_notification(_h_event: u32) -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::LAST_ERROR;

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    /// The policy exports: GetProfileType writes its flags (a null pointer refuses with
    /// ERROR_INVALID_PARAMETER), RefreshPolicy succeeds as a no-op, the critical section enters
    /// with a non-null handle and leaves it, a null handle refusing with ERROR_INVALID_PARAMETER.
    #[test]
    fn the_policy_calls_succeed_as_no_ops() {
        LAST_ERROR.with(|error| error.set(0));
        let mut flags = 0xCCCC_CCCC;
        // SAFETY: the out pointer is the call's contract.
        unsafe {
            assert_eq!(get_profile_type(&mut flags), 1);
            assert_ne!(flags, 0xCCCC_CCCC);
            assert_eq!(get_profile_type(core::ptr::null_mut()), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

            assert_eq!(refresh_policy(1), 1);
            assert_eq!(refresh_policy(0), 1);

            let section = enter_critical_policy_section(0);
            assert_ne!(section, 0);
            assert_eq!(leave_critical_policy_section(section), 1);
            assert_ne!(enter_critical_policy_section(1), 0);
            assert_eq!(leave_critical_policy_section(0), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        }
    }

    /// The GPO exports: the list calls refuse with ERROR_INVALID_PARAMETER (a null list out
    /// included), the frees succeed, the applied-list and completion calls answer
    /// ERROR_INVALID_PARAMETER as their return value, and the notifications succeed.
    #[test]
    fn the_gpo_calls_refuse_or_succeed_as_no_ops() {
        LAST_ERROR.with(|error| error.set(0));
        let mut list: *mut u8 = core::ptr::null_mut();
        // SAFETY: the pointers are the calls' contracts.
        unsafe {
            assert_eq!(
                get_gpo_list_a(
                    0,
                    core::ptr::null(),
                    core::ptr::null(),
                    core::ptr::null(),
                    0,
                    &mut list
                ),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert!(list.is_null());
            assert_eq!(
                get_gpo_list_w(
                    0,
                    core::ptr::null(),
                    core::ptr::null(),
                    core::ptr::null(),
                    0,
                    &mut list
                ),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(
                get_gpo_list_a(
                    0,
                    core::ptr::null(),
                    core::ptr::null(),
                    core::ptr::null(),
                    0,
                    core::ptr::null_mut()
                ),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

            assert_eq!(free_gpo_list_a(core::ptr::null_mut()), 1);
            assert_eq!(free_gpo_list_w(core::ptr::null_mut()), 1);

            assert_eq!(
                get_applied_gpo_list_a(
                    0,
                    core::ptr::null(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    &mut list
                ),
                ERROR_INVALID_PARAMETER
            );
            assert_eq!(
                get_applied_gpo_list_w(
                    0,
                    core::ptr::null(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    &mut list
                ),
                ERROR_INVALID_PARAMETER
            );
            assert_eq!(
                process_group_policy_completed(core::ptr::null_mut(), core::ptr::null_mut(), 0),
                ERROR_INVALID_PARAMETER
            );

            assert_eq!(register_gp_notification(0, 0), 1);
            assert_eq!(unregister_gp_notification(0), 1);
        }
    }
}
