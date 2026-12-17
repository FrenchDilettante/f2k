//! msgina's user-mode code: the GINA stub's answers to the Wlx* calls winlogon makes after
//! loading the DLL. The stub auto-logs-on: `WlxLoggedOutSAS` answers WLX_SAS_ACTION_LOGON (the
//! token the logon hands over is later work, so the token out-parameter is not filled yet), and
//! the shutdown/lock/workstation answers are the ruled WLX_SAS_ACTION_* values.
//!
//! An export here is an `extern "system"` function named `f2k_export_<Name>`, which the DLL's
//! module-definition file exports under its name (build-support/stubs.rs finds them; the export
//! spec declares it `impl = { native = "<Name>" }`). The DLL (src/main.rs) links this library; the
//! host tests run its code directly.

#![cfg_attr(not(test), no_std)]

use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

/// WLX_CURRENT_VERSION: the dispatch-table version winlogon negotiates (1.3).
pub const WLX_CURRENT_VERSION: u32 = 0x0001_0003;

/// WLX_SAS_ACTION_LOGON: a SAS answered with a logon.
pub const WLX_SAS_ACTION_LOGON: i32 = 1;
/// WLX_SAS_ACTION_NONE: a SAS answered with nothing.
pub const WLX_SAS_ACTION_NONE: i32 = 2;
/// WLX_SAS_ACTION_UNLOCK_WKSTA: a locked workstation's SAS answered with an unlock.
pub const WLX_SAS_ACTION_UNLOCK_WKSTA: i32 = 8;

/// WLX_SAS_TYPE_CTRL_ALT_DEL: the SAS type the Ctrl+Alt+Del chord carries.
pub const WLX_SAS_TYPE_CTRL_ALT_DEL: u32 = 1;

/// What `WlxInitialize` kept of winlogon's: the dispatch table it passed and its hWlx handle.
static DISPATCH: AtomicPtr<u8> = AtomicPtr::new(core::ptr::null_mut());
static HWX: AtomicU32 = AtomicU32::new(0);

/// WlxNegotiate: the version negotiation at the load. The stub speaks dispatch version 1.3, so it
/// accepts any winlogon version and reports the lower of the two — never more than
/// WLX_CURRENT_VERSION, a level above which winlogon cannot support the GINA.
///
/// # Safety
///
/// `pdw_dll_version` is writable or null (a null one fails the negotiation).
#[unsafe(export_name = "f2k_export_WlxNegotiate")]
pub unsafe extern "system" fn wlx_negotiate(
    dw_winlogon_version: u32,
    pdw_dll_version: *mut u32,
) -> u32 {
    if pdw_dll_version.is_null() {
        return 0;
    }
    // SAFETY: the caller's out parameter, the contract.
    unsafe { *pdw_dll_version = dw_winlogon_version.min(WLX_CURRENT_VERSION) };
    1
}

/// WlxInitialize: the stub keeps the hWlx handle and the winlogon dispatch table it is passed
/// (to call winlogon back through, as the interface intends) and hands back its context: the
/// handle itself, a non-null marker.
///
/// # Safety
///
/// `pWlxContext` is writable or null (a null one fails the initialization).
#[unsafe(export_name = "f2k_export_WlxInitialize")]
pub unsafe extern "system" fn wlx_initialize(
    _lp_winsta: *const u16,
    h_wlx: u32,
    _reserved: *mut u8,
    p_winlogon_functions: *mut u8,
    p_wlx_context: *mut *mut u8,
) -> u32 {
    if p_wlx_context.is_null() {
        return 0;
    }
    HWX.store(h_wlx, Ordering::Relaxed);
    DISPATCH.store(p_winlogon_functions, Ordering::Relaxed);
    // SAFETY: the caller's out parameter, the contract.
    unsafe { *p_wlx_context = h_wlx as usize as *mut u8 };
    1
}

/// WlxDisplaySASNotice: the logon prompt's notice — the stub shows nothing.
///
/// # Safety
///
/// The context pointer is the one WlxInitialize handed back.
#[unsafe(export_name = "f2k_export_WlxDisplaySASNotice")]
pub unsafe extern "system" fn wlx_display_sas_notice(_p_wlx_context: *mut u8) {}

/// WlxLoggedOutSAS: the logon attempt — the stub auto-logs-on the built-in administrator, so it
/// answers WLX_SAS_ACTION_LOGON. The token out-parameter is later work: not filled yet.
///
/// # Safety
///
/// The pointers are winlogon's, as the interface passes them; the stub reads none of them.
#[unsafe(export_name = "f2k_export_WlxLoggedOutSAS")]
pub unsafe extern "system" fn wlx_logged_out_sas(
    _p_wlx_context: *mut u8,
    _dw_sas_type: u32,
    _p_authentication_id: *mut u8,
    _p_logon_sid: *mut u8,
    _pdw_options: *mut u32,
    _ph_token: *mut u32,
    _p_mpr_info: *mut u8,
    _p_profile: *mut *mut u8,
) -> i32 {
    WLX_SAS_ACTION_LOGON
}

/// WlxActivateUserShell: the shell start is later work — the stub answers FALSE, no shell started.
///
/// # Safety
///
/// The strings are NUL-terminated or null; the stub reads none of them.
#[unsafe(export_name = "f2k_export_WlxActivateUserShell")]
pub unsafe extern "system" fn wlx_activate_user_shell(
    _p_wlx_context: *mut u8,
    _psz_desktop: *const u16,
    _psz_logon_scripts: *const u16,
    _p_environment: *mut u8,
) -> u32 {
    0
}

/// WlxLoggedOnSAS: a SAS while logged on — the stub answers WLX_SAS_ACTION_NONE, stay logged on.
///
/// # Safety
///
/// As WlxLoggedOutSAS's.
#[unsafe(export_name = "f2k_export_WlxLoggedOnSAS")]
pub unsafe extern "system" fn wlx_logged_on_sas(
    _p_wlx_context: *mut u8,
    _dw_sas_type: u32,
    _p_reserved: *mut u8,
) -> i32 {
    WLX_SAS_ACTION_NONE
}

/// WlxDisplayLockedNotice: the locked workstation's notice — the stub shows nothing.
///
/// # Safety
///
/// As WlxDisplaySASNotice's.
#[unsafe(export_name = "f2k_export_WlxDisplayLockedNotice")]
pub unsafe extern "system" fn wlx_display_locked_notice(_p_wlx_context: *mut u8) {}

/// WlxWkstaLockedSAS: a SAS while locked — the stub answers WLX_SAS_ACTION_UNLOCK_WKSTA.
///
/// # Safety
///
/// As WlxLoggedOnSAS's.
#[unsafe(export_name = "f2k_export_WlxWkstaLockedSAS")]
pub unsafe extern "system" fn wlx_wksta_locked_sas(
    _p_wlx_context: *mut u8,
    _dw_sas_type: u32,
) -> i32 {
    WLX_SAS_ACTION_UNLOCK_WKSTA
}

/// WlxIsLockOk: locking the workstation is allowed.
///
/// # Safety
///
/// As WlxDisplaySASNotice's.
#[unsafe(export_name = "f2k_export_WlxIsLockOk")]
pub unsafe extern "system" fn wlx_is_lock_ok(_p_wlx_context: *mut u8) -> u32 {
    1
}

/// WlxIsLogoffOk: logging off is allowed.
///
/// # Safety
///
/// As WlxDisplaySASNotice's.
#[unsafe(export_name = "f2k_export_WlxIsLogoffOk")]
pub unsafe extern "system" fn wlx_is_logoff_ok(_p_wlx_context: *mut u8) -> u32 {
    1
}

/// WlxLogoff: the logoff notification — the stub has nothing to undo.
///
/// # Safety
///
/// As WlxDisplaySASNotice's.
#[unsafe(export_name = "f2k_export_WlxLogoff")]
pub unsafe extern "system" fn wlx_logoff(_p_wlx_context: *mut u8) {}

/// WlxShutdown: the shutdown notification — the stub has nothing to do.
///
/// # Safety
///
/// As WlxDisplaySASNotice's.
#[unsafe(export_name = "f2k_export_WlxShutdown")]
pub unsafe extern "system" fn wlx_shutdown(_p_wlx_context: *mut u8, _dw_shutdown_type: u32) {}

// The exports' descriptions (`spec`), generated from exports.toml (tools/exportgen).
include!(concat!(env!("OUT_DIR"), "/exports.rs"));

#[cfg(test)]
mod tests {
    use super::*;

    /// The stub's negotiation: it accepts any winlogon version and reports the lower of the two,
    /// never more than WLX_CURRENT_VERSION; a null out-parameter fails it.
    #[test]
    fn negotiate_accepts_up_to_the_current_version() {
        let mut level = 0;
        // SAFETY: the out parameter is writable.
        assert_eq!(unsafe { wlx_negotiate(WLX_CURRENT_VERSION, &mut level) }, 1);
        assert_eq!(level, WLX_CURRENT_VERSION);
        // A lower offered version is accepted, reported as is.
        assert_eq!(unsafe { wlx_negotiate(0x0001_0002, &mut level) }, 1);
        assert_eq!(level, 0x0001_0002);
        // A higher offered version is met with the stub's own level, still within the current one.
        assert_eq!(unsafe { wlx_negotiate(0x0001_0004, &mut level) }, 1);
        assert_eq!(level, WLX_CURRENT_VERSION);
        assert_eq!(
            unsafe { wlx_negotiate(WLX_CURRENT_VERSION, core::ptr::null_mut()) },
            0
        );
    }

    /// The stub's initialization: TRUE, a non-null context, and winlogon's table and handle kept.
    #[test]
    fn initialize_keeps_the_table_and_hands_back_a_context() {
        let mut table = [0usize; 25];
        let mut context = core::ptr::null_mut();
        // SAFETY: the out parameter is writable.
        assert_eq!(
            unsafe {
                wlx_initialize(
                    core::ptr::null(),
                    0x1234,
                    core::ptr::null_mut(),
                    table.as_mut_ptr().cast(),
                    &mut context,
                )
            },
            1
        );
        assert_eq!(context as usize, 0x1234, "the context is the hWlx handle");
        assert_eq!(HWX.load(Ordering::Relaxed), 0x1234);
        assert_eq!(
            DISPATCH.load(Ordering::Relaxed),
            table.as_mut_ptr().cast::<u8>(),
            "the dispatch table winlogon passed is kept"
        );
        assert_eq!(
            unsafe {
                wlx_initialize(
                    core::ptr::null(),
                    1,
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                )
            },
            0,
            "a null context out-parameter fails it"
        );
    }

    /// The stub's SAS answers: the logon attempt auto-logs-on, the logged-on SAS does nothing, the
    /// locked SAS unlocks, and the shell start is not done yet.
    #[test]
    fn the_sas_answers_are_the_ruled_actions() {
        let context = 0x1234usize as *mut u8;
        // SAFETY: the stub reads none of the pointers.
        unsafe {
            assert_eq!(
                wlx_logged_out_sas(
                    context,
                    0,
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut(),
                    core::ptr::null_mut()
                ),
                WLX_SAS_ACTION_LOGON
            );
            assert_eq!(
                wlx_logged_on_sas(context, 0, core::ptr::null_mut()),
                WLX_SAS_ACTION_NONE
            );
            // The Ctrl+Alt+Del chord's SAS, while logged on: the stub answers NONE, stay logged on.
            assert_eq!(
                wlx_logged_on_sas(context, WLX_SAS_TYPE_CTRL_ALT_DEL, core::ptr::null_mut()),
                WLX_SAS_ACTION_NONE
            );
            assert_eq!(
                wlx_wksta_locked_sas(context, 0),
                WLX_SAS_ACTION_UNLOCK_WKSTA
            );
            assert_eq!(
                wlx_activate_user_shell(
                    context,
                    core::ptr::null(),
                    core::ptr::null(),
                    core::ptr::null_mut()
                ),
                0
            );
        }
    }

    /// The lock and logoff are allowed; the notices, the logoff and the shutdown return nothing.
    #[test]
    fn the_lock_logoff_and_notifications() {
        let context = 0x1234usize as *mut u8;
        // SAFETY: the stub reads none of the pointers.
        unsafe {
            assert_eq!(wlx_is_lock_ok(context), 1);
            assert_eq!(wlx_is_logoff_ok(context), 1);
            wlx_display_sas_notice(context);
            wlx_display_locked_notice(context);
            wlx_logoff(context);
            wlx_shutdown(context, 0);
        }
    }
}
