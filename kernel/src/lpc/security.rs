//! LPC's security checks: NtSecureConnectPort's server SID (the connection port's server must run
//! as the user the client requires), and the connect check a port's own security descriptor runs
//! (NtConnectPort's PORT_CONNECT grant — the shape a session port carries).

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

    /// The connect check a port's descriptor runs (NtConnectPort's PORT_CONNECT grant, user
    /// mode): a port whose descriptor allows only LocalSystem — the shape a session port carries
    /// — grants the session manager's connect and refuses any other user's, an administrator's
    /// among them, before the request is queued.
    #[test]
    fn a_session_ports_descriptor_refuses_a_non_system_connect() {
        use rtl::nt::access::PORT_CONNECT;

        use crate::ob::grant::granted_access;
        use crate::ob::ObjectType;
        use crate::sec::testkit::{allowed, sd, user_sid};
        use crate::sec::{CallerMode, SidAndAttributes, Subject, TokenView, SE_GROUP_ENABLED};

        /// PORT_ALL_ACCESS: STANDARD_RIGHTS_REQUIRED | SYNCHRONIZE | PORT_CONNECT.
        const PORT_ALL_ACCESS: u32 = 0x001F_0001;

        /// The check run as the subject of `user` and `groups`, in user mode.
        fn run(descriptor: &[u8], user: &[u8], groups: &[(&[u8], u32)]) -> Result<u32, NtStatus> {
            let mut sids = [SidAndAttributes {
                sid: &[],
                attributes: 0,
            }; 10];
            sids[0] = SidAndAttributes {
                sid: user,
                attributes: 0,
            };
            for (index, (sid, attributes)) in groups.iter().enumerate() {
                sids[index + 1] = SidAndAttributes {
                    sid,
                    attributes: *attributes,
                };
            }
            let token = TokenView {
                sids: &sids[..groups.len() + 1],
                owner: user,
                privileges: &[],
            };
            granted_access(
                ObjectType::Port,
                PORT_CONNECT,
                descriptor,
                Subject {
                    effective: token,
                    primary: token,
                },
                CallerMode::User,
            )
        }

        let system: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
        let descriptor = sd(&system, &[allowed(PORT_ALL_ACCESS, &system)]);
        // The session manager's connect: LocalSystem's, granted.
        assert_eq!(run(&descriptor, &system, &[]), Ok(PORT_CONNECT));
        // Any other user's connect — an administrator's, Administrators enabled among its
        // groups — is refused.
        let administrator = user_sid();
        let admins: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 0x20, 2, 0, 0];
        assert_eq!(
            run(&descriptor, &administrator, &[(&admins, SE_GROUP_ENABLED)]),
            Err(STATUS_ACCESS_DENIED)
        );
    }
}
