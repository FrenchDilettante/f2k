//! The profile exports: the profile-directory queries, which answer the one profile tree the
//! system carries, and the per-token calls (the user's profile directory, the load/unload), which
//! refuse the tokens the stub cannot validate, plus DeleteProfile.

use rtl::winerror::*;

use crate::fail;

/// The profile tree the system carries: all profiles under one directory, the default and the
/// all-users profiles as its subdirectories.
const PROFILES_DIR: &str = "C:\\Documents and Settings";
const DEFAULT_USER_DIR: &str = "C:\\Documents and Settings\\Default User";
const ALL_USERS_DIR: &str = "C:\\Documents and Settings\\All Users";

/// The PROFILEINFO the load-profile calls take, in either character width (the layout is the same).
#[repr(C)]
pub struct ProfileInfo {
    dw_size: u32,
    dw_flags: u32,
    lp_user_name: usize,
    lp_profile_path: usize,
    lp_default_path: usize,
    lp_server_name: usize,
    lp_policy_path: usize,
    h_profile: usize,
}

/// What LoadUserProfileA leaves in the structure's profile handle when it refuses the token: a
/// non-null marker, so the caller can tell a profile was at least begun.
const REFUSED_PROFILE: usize = 0xFFFF_FFFD;

/// One of the directory queries, ANSI: the directory's path into the caller's buffer. A null
/// buffer or size pointer refuses with ERROR_INVALID_PARAMETER; a too-small size answers the size
/// needed (the NUL included) with ERROR_INSUFFICIENT_BUFFER.
unsafe fn copy_dir_a(dir: &str, buf: *mut u8, size: *mut u32) -> u32 {
    if buf.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    if size.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let needed = dir.len() as u32 + 1;
    // SAFETY: the caller's size pointer, the contract.
    if unsafe { *size } < needed {
        // SAFETY: as above.
        unsafe { *size = needed };
        return fail(ERROR_INSUFFICIENT_BUFFER);
    }
    // SAFETY: the caller's buffer holds *size bytes.
    unsafe { core::ptr::copy_nonoverlapping(dir.as_ptr(), buf, dir.len()) };
    // SAFETY: as above.
    unsafe { *buf.wrapping_add(dir.len()) = 0 };
    // SAFETY: the caller's size pointer, the contract.
    unsafe { *size = dir.len() as u32 };
    1
}

/// One of the directory queries, wide: as [`copy_dir_a`], but a null buffer answers
/// ERROR_INSUFFICIENT_BUFFER, not ERROR_INVALID_PARAMETER.
unsafe fn copy_dir_w(dir: &str, buf: *mut u16, size: *mut u32) -> u32 {
    if buf.is_null() {
        return fail(ERROR_INSUFFICIENT_BUFFER);
    }
    if size.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let needed = dir.len() as u32 + 1;
    // SAFETY: the caller's size pointer, the contract.
    if unsafe { *size } < needed {
        // SAFETY: as above.
        unsafe { *size = needed };
        return fail(ERROR_INSUFFICIENT_BUFFER);
    }
    for (i, byte) in dir.bytes().enumerate() {
        // SAFETY: the caller's buffer holds *size wide characters.
        unsafe { *buf.wrapping_add(i) = byte as u16 };
    }
    // SAFETY: as above.
    unsafe { *buf.wrapping_add(dir.len()) = 0 };
    // SAFETY: the caller's size pointer, the contract.
    unsafe { *size = dir.len() as u32 };
    1
}

/// GetProfilesDirectoryA: the profiles directory, ANSI.
///
/// # Safety
///
/// `lp_profile_dir` holds `*lpcch_size` bytes or is null; `lpcch_size` is writable or null.
#[unsafe(export_name = "f2k_export_GetProfilesDirectoryA")]
pub unsafe extern "system" fn get_profiles_directory_a(
    lp_profile_dir: *mut u8,
    lpcch_size: *mut u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { copy_dir_a(PROFILES_DIR, lp_profile_dir, lpcch_size) }
}

/// GetProfilesDirectoryW: the profiles directory, wide.
///
/// # Safety
///
/// `lp_profile_dir` holds `*lpcch_size` wide characters or is null; `lpcch_size` is writable or
/// null.
#[unsafe(export_name = "f2k_export_GetProfilesDirectoryW")]
pub unsafe extern "system" fn get_profiles_directory_w(
    lp_profile_dir: *mut u16,
    lpcch_size: *mut u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { copy_dir_w(PROFILES_DIR, lp_profile_dir, lpcch_size) }
}

/// GetDefaultUserProfileDirectoryA: the default user's profile directory, ANSI.
///
/// # Safety
///
/// As GetProfilesDirectoryA's.
#[unsafe(export_name = "f2k_export_GetDefaultUserProfileDirectoryA")]
pub unsafe extern "system" fn get_default_user_profile_directory_a(
    lp_profile_dir: *mut u8,
    lpcch_size: *mut u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { copy_dir_a(DEFAULT_USER_DIR, lp_profile_dir, lpcch_size) }
}

/// GetDefaultUserProfileDirectoryW: the default user's profile directory, wide.
///
/// # Safety
///
/// As GetProfilesDirectoryW's.
#[unsafe(export_name = "f2k_export_GetDefaultUserProfileDirectoryW")]
pub unsafe extern "system" fn get_default_user_profile_directory_w(
    lp_profile_dir: *mut u16,
    lpcch_size: *mut u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { copy_dir_w(DEFAULT_USER_DIR, lp_profile_dir, lpcch_size) }
}

/// GetAllUsersProfileDirectoryA: the all-users profile directory, ANSI.
///
/// # Safety
///
/// As GetProfilesDirectoryA's.
#[unsafe(export_name = "f2k_export_GetAllUsersProfileDirectoryA")]
pub unsafe extern "system" fn get_all_users_profile_directory_a(
    lp_profile_dir: *mut u8,
    lpcch_size: *mut u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { copy_dir_a(ALL_USERS_DIR, lp_profile_dir, lpcch_size) }
}

/// GetAllUsersProfileDirectoryW: the all-users profile directory, wide.
///
/// # Safety
///
/// As GetProfilesDirectoryW's.
#[unsafe(export_name = "f2k_export_GetAllUsersProfileDirectoryW")]
pub unsafe extern "system" fn get_all_users_profile_directory_w(
    lp_profile_dir: *mut u16,
    lpcch_size: *mut u32,
) -> u32 {
    // SAFETY: the caller's contract.
    unsafe { copy_dir_w(ALL_USERS_DIR, lp_profile_dir, lpcch_size) }
}

/// GetUserProfileDirectoryW: the token's user's profile directory. The stub validates no
/// tokens, so every call refuses: a null token with ERROR_INVALID_HANDLE, a non-null one's null
/// size pointer with ERROR_INVALID_PARAMETER.
///
/// # Safety
///
/// `lp_profile_dir` holds `*lpcch_size` wide characters or is null; `lpcch_size` is writable or
/// null.
#[unsafe(export_name = "f2k_export_GetUserProfileDirectoryW")]
pub unsafe extern "system" fn get_user_profile_directory_w(
    h_token: u32,
    lp_profile_dir: *mut u16,
    lpcch_size: *mut u32,
) -> u32 {
    if h_token == 0 {
        return fail(ERROR_INVALID_HANDLE);
    }
    if lpcch_size.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let _ = lp_profile_dir;
    fail(ERROR_INVALID_HANDLE)
}

/// GetUserProfileDirectoryA: as the W call, but a null buffer or size pointer refuses with
/// ERROR_INVALID_PARAMETER before the token is looked at.
///
/// # Safety
///
/// As GetUserProfileDirectoryW's, in bytes.
#[unsafe(export_name = "f2k_export_GetUserProfileDirectoryA")]
pub unsafe extern "system" fn get_user_profile_directory_a(
    h_token: u32,
    lp_profile_dir: *mut u8,
    lpcch_size: *mut u32,
) -> u32 {
    if lp_profile_dir.is_null() || lpcch_size.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let _ = h_token;
    fail(ERROR_INVALID_HANDLE)
}

/// LoadUserProfileW: load the user's profile. The stub loads no profiles: a null structure or a
/// wrong dwSize refuses with ERROR_INVALID_PARAMETER, any token with ERROR_INVALID_HANDLE.
///
/// # Safety
///
/// `p_info` is writable or null.
#[unsafe(export_name = "f2k_export_LoadUserProfileW")]
pub unsafe extern "system" fn load_user_profile_w(h_token: u32, p_info: *mut ProfileInfo) -> u32 {
    if p_info.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the caller's structure, the contract.
    if unsafe { (*p_info).dw_size } != core::mem::size_of::<ProfileInfo>() as u32 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let _ = h_token;
    fail(ERROR_INVALID_HANDLE)
}

/// LoadUserProfileA: as the W call, but the refusal leaves the profile handle marked, so the
/// caller sees a profile was begun.
///
/// # Safety
///
/// `p_info` is writable or null.
#[unsafe(export_name = "f2k_export_LoadUserProfileA")]
pub unsafe extern "system" fn load_user_profile_a(h_token: u32, p_info: *mut ProfileInfo) -> u32 {
    if p_info.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    // SAFETY: the caller's structure, the contract.
    if unsafe { (*p_info).dw_size } != core::mem::size_of::<ProfileInfo>() as u32 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let _ = h_token;
    // SAFETY: as above.
    unsafe { (*p_info).h_profile = REFUSED_PROFILE };
    fail(ERROR_INVALID_HANDLE)
}

/// UnloadUserProfile: unload a loaded profile. A null profile handle refuses with
/// ERROR_INVALID_PARAMETER, any other (the stub loaded none) with ERROR_INVALID_HANDLE.
///
/// # Safety
///
/// No pointers; both arguments are values.
#[unsafe(export_name = "f2k_export_UnloadUserProfile")]
pub unsafe extern "system" fn unload_user_profile(h_token: u32, h_profile: u32) -> u32 {
    let _ = h_token;
    if h_profile == 0 {
        return fail(ERROR_INVALID_PARAMETER);
    }
    fail(ERROR_INVALID_HANDLE)
}

/// DeleteProfileA: delete a user's profile. A null SID refuses with ERROR_INVALID_PARAMETER; any
/// other SID is one the stub knows no profile for, ERROR_FILE_NOT_FOUND.
///
/// # Safety
///
/// The strings are NUL-terminated or null.
#[unsafe(export_name = "f2k_export_DeleteProfileA")]
pub unsafe extern "system" fn delete_profile_a(
    lp_sid: *const u8,
    _lp_profile_path: *const u8,
    _lp_server_name: *const u8,
) -> u32 {
    if lp_sid.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    fail(ERROR_FILE_NOT_FOUND)
}

/// DeleteProfileW: as the A call, wide strings.
///
/// # Safety
///
/// As DeleteProfileA's, wide.
#[unsafe(export_name = "f2k_export_DeleteProfileW")]
pub unsafe extern "system" fn delete_profile_w(
    lp_sid: *const u16,
    _lp_profile_path: *const u16,
    _lp_server_name: *const u16,
) -> u32 {
    if lp_sid.is_null() {
        return fail(ERROR_INVALID_PARAMETER);
    }
    fail(ERROR_FILE_NOT_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::host::LAST_ERROR;

    fn last_error() -> u32 {
        LAST_ERROR.with(|error| error.get())
    }

    fn reset() {
        LAST_ERROR.with(|error| error.set(0));
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(core::iter::once(0)).collect()
    }

    fn narrow(text: &[u16]) -> String {
        String::from_utf16_lossy(&text[..text.iter().position(|&c| c == 0).unwrap_or(text.len())])
    }

    /// The directory queries: the path on a full buffer, the size needed on a zero or one-unit
    /// size, and the refusals (the A form's null buffer and both forms' null size pointer with
    /// ERROR_INVALID_PARAMETER; the W form's null buffer answers ERROR_INSUFFICIENT_BUFFER).
    #[test]
    fn the_directory_queries_answer_the_profile_tree() {
        reset();
        let mut buf = [0u8; 260];
        let mut size = 260u32;
        // SAFETY: the buffers are the call's contract.
        unsafe {
            assert_eq!(get_profiles_directory_a(buf.as_mut_ptr(), &mut size), 1);
            assert_eq!(last_error(), 0);
            assert_eq!(&buf[..size as usize], PROFILES_DIR.as_bytes());
            assert_eq!(buf[size as usize], 0);

            size = 0;
            assert_eq!(get_profiles_directory_a(buf.as_mut_ptr(), &mut size), 0);
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
            assert_eq!(size, PROFILES_DIR.len() as u32 + 1);

            size = 1;
            assert_eq!(get_profiles_directory_a(buf.as_mut_ptr(), &mut size), 0);
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);

            assert_eq!(
                get_profiles_directory_a(core::ptr::null_mut(), &mut size),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

            assert_eq!(
                get_profiles_directory_a(buf.as_mut_ptr(), core::ptr::null_mut()),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        }

        let mut wbuf = [0u16; 260];
        let mut size = 260u32;
        // SAFETY: as above, wide.
        unsafe {
            assert_eq!(get_profiles_directory_w(wbuf.as_mut_ptr(), &mut size), 1);
            assert_eq!(narrow(&wbuf), PROFILES_DIR);

            size = 0;
            assert_eq!(get_profiles_directory_w(wbuf.as_mut_ptr(), &mut size), 0);
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);
            assert_eq!(size, PROFILES_DIR.len() as u32 + 1);

            size = 1;
            assert_eq!(
                get_profiles_directory_w(core::ptr::null_mut(), &mut size),
                0
            );
            assert_eq!(last_error(), ERROR_INSUFFICIENT_BUFFER);

            assert_eq!(
                get_profiles_directory_w(wbuf.as_mut_ptr(), core::ptr::null_mut()),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        }

        // SAFETY: the buffers are the call's contract.
        unsafe {
            let mut buf = [0u8; 260];
            let mut size = 260u32;
            assert_eq!(
                get_default_user_profile_directory_a(buf.as_mut_ptr(), &mut size),
                1
            );
            assert_eq!(&buf[..size as usize], DEFAULT_USER_DIR.as_bytes());
            let mut wbuf = [0u16; 260];
            let mut size = 260u32;
            assert_eq!(
                get_all_users_profile_directory_w(wbuf.as_mut_ptr(), &mut size),
                1
            );
            assert_eq!(narrow(&wbuf), ALL_USERS_DIR);
        }
    }

    /// GetUserProfileDirectory: every token refuses — a null one with ERROR_INVALID_HANDLE (its
    /// size pointer still checked on the W form, with ERROR_INVALID_PARAMETER), a non-null one's
    /// null size pointer likewise; the A form checks its buffer and size pointer first.
    #[test]
    fn the_user_profile_directory_refuses_every_token() {
        reset();
        let mut buf = [0u16; 260];
        let mut size = 260u32;
        // SAFETY: the buffers are the call's contract.
        unsafe {
            assert_eq!(
                get_user_profile_directory_w(0, buf.as_mut_ptr(), &mut size),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(
                get_user_profile_directory_w(0, buf.as_mut_ptr(), core::ptr::null_mut()),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(
                get_user_profile_directory_w(0x1234, buf.as_mut_ptr(), &mut size),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(
                get_user_profile_directory_w(0x1234, buf.as_mut_ptr(), core::ptr::null_mut()),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

            let mut abuf = [0u8; 260];
            let mut size = 260u32;
            assert_eq!(
                get_user_profile_directory_a(0, abuf.as_mut_ptr(), &mut size),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(
                get_user_profile_directory_a(0, core::ptr::null_mut(), &mut size),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(
                get_user_profile_directory_a(0, abuf.as_mut_ptr(), core::ptr::null_mut()),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(
                get_user_profile_directory_a(0x1234, abuf.as_mut_ptr(), &mut size),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
        }
    }

    /// LoadUserProfile/UnloadUserProfile: a null structure or a wrong dwSize refuses with
    /// ERROR_INVALID_PARAMETER, any token with ERROR_INVALID_HANDLE (the A form marking the
    /// profile handle); UnloadUserProfile of a null handle refuses with ERROR_INVALID_PARAMETER,
    /// of any other with ERROR_INVALID_HANDLE. DeleteProfile: a null SID refuses with
    /// ERROR_INVALID_PARAMETER, any other with ERROR_FILE_NOT_FOUND.
    #[test]
    fn load_unload_and_delete_profile_refuse() {
        reset();
        let user = wide("user");
        let mut info = ProfileInfo {
            dw_size: core::mem::size_of::<ProfileInfo>() as u32,
            dw_flags: 1,
            lp_user_name: user.as_ptr() as usize,
            lp_profile_path: 0,
            lp_default_path: 0,
            lp_server_name: 0,
            lp_policy_path: 0,
            h_profile: 0,
        };
        // SAFETY: the structure is the call's contract.
        unsafe {
            assert_eq!(load_user_profile_w(0, &mut info), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_eq!(info.h_profile, 0, "the W form leaves the handle alone");

            assert_eq!(load_user_profile_a(0, &mut info), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);
            assert_ne!(info.h_profile, 0, "the A form marks the handle");

            info.dw_size = 4;
            assert_eq!(load_user_profile_w(0, &mut info), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(load_user_profile_w(0, core::ptr::null_mut()), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

            assert_eq!(unload_user_profile(0, 0), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(unload_user_profile(0, 0x1234), 0);
            assert_eq!(last_error(), ERROR_INVALID_HANDLE);

            let sid_a = b"S-1-5-21-0-0-0-1000\0";
            let sid_w = wide("S-1-5-21-0-0-0-1000");
            assert_eq!(
                delete_profile_a(sid_a.as_ptr(), core::ptr::null(), core::ptr::null()),
                0
            );
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
            assert_eq!(
                delete_profile_a(core::ptr::null(), core::ptr::null(), core::ptr::null()),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(
                delete_profile_w(sid_w.as_ptr(), core::ptr::null(), core::ptr::null()),
                0
            );
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
            assert_eq!(
                delete_profile_w(core::ptr::null(), core::ptr::null(), core::ptr::null()),
                0
            );
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        }
    }
}
