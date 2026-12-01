//! LPC's security checks: NtSecureConnectPort's server SID (the connection port's server must run
//! as the user the client requires).

use crate::status::*;

/// NtSecureConnectPort's check, before the request is queued: the server process's token user
/// (`server_user`; none when its process is gone) must be the RequiredServerSid, byte for byte
/// (RtlEqualSid), else STATUS_SERVER_SID_MISMATCH.
#[cfg_attr(not(target_arch = "x86"), allow(dead_code))] // the service using it is the target's
pub fn check_server_sid(required: &[u8], server_user: Option<&[u8]>) -> Result<(), NtStatus> {
    match server_user {
        Some(user) if user == required => Ok(()),
        _ => Err(STATUS_SERVER_SID_MISMATCH),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    const ADMINISTRATORS: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 2, 0, 0];

    /// The server's user must be the required SID exactly; a gone server matches nothing.
    #[test]
    fn the_servers_user_must_be_the_required_sid() {
        assert_eq!(check_server_sid(&SYSTEM, Some(&SYSTEM)), Ok(()));
        assert_eq!(
            check_server_sid(&SYSTEM, Some(&ADMINISTRATORS)),
            Err(STATUS_SERVER_SID_MISMATCH)
        );
        assert_eq!(
            check_server_sid(&SYSTEM[..8], Some(&SYSTEM)),
            Err(STATUS_SERVER_SID_MISMATCH),
            "a prefix is not the SID"
        );
        assert_eq!(
            check_server_sid(&SYSTEM, None),
            Err(STATUS_SERVER_SID_MISMATCH)
        );
    }
}
