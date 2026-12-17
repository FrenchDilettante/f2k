//! The process's own token, as a native program looks at it, and another process's through its
//! handle: opened for query (NtOpenProcessToken), its user (NtQueryInformationToken's TokenUser)
//! and the state of one of its privileges (TokenPrivileges). An answer is read into the caller's
//! buffer and parsed from its bytes (no pointer into it is trusted): the user's SID shown as text
//! (`S-1-5-18`), a privilege's attributes found by its LUID.

use core::fmt;

#[cfg(all(target_arch = "x86", target_os = "windows"))]
pub use calls::*;

/// The little-endian word at `at` of `bytes`.
fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// A SID's bytes, shown as text: `S-1-<authority>-<sub>-…`; `S-?` for bytes that are not one.
pub struct SidText<'b>(pub &'b [u8]);

impl fmt::Display for SidText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sid = self.0;
        let count = sid.get(1).copied().unwrap_or(0) as usize;
        if sid.len() < 8 + 4 * count {
            return f.write_str("S-?");
        }
        let authority = sid[2..8]
            .iter()
            .fold(0u64, |value, &byte| value << 8 | u64::from(byte));
        write!(f, "S-{}-{}", sid[0], authority)?;
        for index in 0..count {
            write!(f, "-{}", word(sid, 8 + 4 * index).unwrap_or(0))?;
        }
        Ok(())
    }
}

/// TOKEN_USER's SID (the SID_AND_ATTRIBUTES, then the SID right after it): the bytes from its
/// offset in the answer to the answer's end; none when the answer is short.
pub fn user_sid(answer: &[u8]) -> Option<&[u8]> {
    answer.get(8..).filter(|sid| sid.len() >= 8)
}

/// The attributes TOKEN_PRIVILEGES gives the privilege whose LUID's low part is `low` (its high
/// part zero); none when the token does not hold it.
pub fn privilege_attributes(answer: &[u8], low: u32) -> Option<u32> {
    let count = word(answer, 0)? as usize;
    (0..count).find_map(|index| {
        let at = 4 + 12 * index;
        (word(answer, at)? == low && word(answer, at + 4)? == 0).then(|| word(answer, at + 8))?
    })
}

/// The services themselves, on the target.
#[cfg(all(target_arch = "x86", target_os = "windows"))]
mod calls {
    use crate::sys::{checked, Handle, Status};

    /// TOKEN_QUERY.
    const TOKEN_QUERY: u32 = 0x0008;
    /// NtCurrentProcess.
    const CURRENT_PROCESS: u32 = 0xFFFF_FFFF;
    /// The information classes: TokenUser and TokenPrivileges.
    pub const TOKEN_USER: u32 = 1;
    pub const TOKEN_PRIVILEGES: u32 = 3;

    #[link(name = "ntdll", kind = "raw-dylib", import_name_type = "undecorated")]
    unsafe extern "system" {
        fn NtOpenProcessToken(process: u32, access: u32, token: *mut u32) -> Status;
        fn NtQueryInformationToken(
            token: u32,
            class: u32,
            information: *mut u8,
            length: u32,
            returned: *mut u32,
        ) -> Status;
    }

    /// The process's own token, opened for query.
    pub fn open_process_token() -> Result<Handle, Status> {
        open_token(CURRENT_PROCESS)
    }

    /// The token of the process `process` names, opened for query.
    pub fn open_token_of(process: &Handle) -> Result<Handle, Status> {
        open_token(process.raw())
    }

    /// The token of the process the handle `process` names, opened for query.
    fn open_token(process: u32) -> Result<Handle, Status> {
        let mut raw = 0u32;
        // SAFETY: a process handle of the program's own (the current process's pseudo-handle
        // included); the handle's slot on this frame.
        checked(unsafe { NtOpenProcessToken(process, TOKEN_QUERY, &raw mut raw) })?;
        Ok(Handle::owned(raw))
    }

    /// The token's information of `class` into `out`: the answer's bytes.
    pub fn query<'o>(token: &Handle, class: u32, out: &'o mut [u8]) -> Result<&'o [u8], Status> {
        let mut returned = 0u32;
        let length = u32::try_from(out.len()).unwrap_or(u32::MAX);
        // SAFETY: `out` is the caller's buffer of `length` bytes, the returned length's slot on
        // this frame.
        checked(unsafe {
            NtQueryInformationToken(
                token.raw(),
                class,
                out.as_mut_ptr(),
                length,
                &raw mut returned,
            )
        })?;
        Ok(&out[..(returned as usize).min(out.len())])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(sid: &[u8]) -> std::string::String {
        std::format!("{}", SidText(sid))
    }

    /// SIDs show as text: SYSTEM's, an account's, and bytes that are not a SID.
    #[test]
    fn sids_show_as_text() {
        assert_eq!(text(&[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0]), "S-1-5-18");
        let mut account = std::vec![1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0];
        account.extend_from_slice(&544u32.to_le_bytes());
        assert_eq!(text(&account), "S-1-5-32-544");
        assert_eq!(text(&[1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0]), "S-?");
    }

    /// TOKEN_USER's SID follows its header; a privilege's attributes are found by its LUID.
    #[test]
    fn answers_are_parsed() {
        let mut user = std::vec![0x08, 0x10, 0, 0, 0, 0, 0, 0];
        user.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0]);
        assert_eq!(text(user_sid(&user).unwrap()), "S-1-5-18");
        assert_eq!(user_sid(&user[..10]), None);
        let mut privileges = 2u32.to_le_bytes().to_vec();
        for (low, attributes) in [(7u32, 3u32), (19, 0)] {
            privileges.extend_from_slice(&low.to_le_bytes());
            privileges.extend_from_slice(&0u32.to_le_bytes());
            privileges.extend_from_slice(&attributes.to_le_bytes());
        }
        assert_eq!(privilege_attributes(&privileges, 7), Some(3));
        assert_eq!(privilege_attributes(&privileges, 19), Some(0));
        assert_eq!(privilege_attributes(&privileges, 16), None);
        assert_eq!(privilege_attributes(&privileges[..20], 19), None);
    }
}
