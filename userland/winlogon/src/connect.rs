//! winlogon's port's security: the security descriptor the port is created with, and the
//! server-side gate on the connecting client. The port (`\BaseNamedObjects\f2k-winlogon`) is the
//! one the session manager sends the Initial Command through, so who may connect to it matters:
//! the descriptor allows only LocalSystem's connects (the kernel checks it at every connect,
//! before the request is queued), and the serve loop accepts only the session manager's
//! connection — the process that started winlogon, its parent — refusing any other, so a process
//! that is not smss never becomes the accepted client whose Initial Command the logon flow
//! trusts. The reports are on the debugger's channel, as the GINA's answers are.

use core::fmt;

/// LocalSystem's SID, S-1-5-18: the user smss and the subsystems it starts run as.
pub const LOCAL_SYSTEM: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];

/// PORT_ALL_ACCESS: STANDARD_RIGHTS_REQUIRED | SYNCHRONIZE | PORT_CONNECT.
pub const PORT_ALL_ACCESS: u32 = 0x001F_0001;

/// The descriptor's parts' offsets in its bytes: the header, then the DACL, then the owner, each
/// dword-aligned.
const HEADER: usize = 20;
/// The DACL's offset: right after the header.
const DACL_AT: usize = HEADER;
/// The DACL's size: its header and the one ACE.
const DACL_LEN: usize = 8 + ACE_LEN;
/// The owner's offset: after the DACL.
const OWNER_AT: usize = DACL_AT + DACL_LEN;
/// An allow ACE's size: its header, the mask and LocalSystem's SID.
const ACE_LEN: usize = 8 + LOCAL_SYSTEM.len();
/// The descriptor's whole size.
pub const DESCRIPTOR_LEN: usize = OWNER_AT + LOCAL_SYSTEM.len();

/// SE_DACL_PRESENT | SE_SELF_RELATIVE: the control of a self-relative descriptor with a DACL.
const CONTROL: u16 = 0x8004;

/// The port's security descriptor, self-relative: owned by LocalSystem, its DACL one allow ACE
/// granting LocalSystem PORT_ALL_ACCESS. The kernel captures it at the port's create and checks
/// it at every connect (PORT_CONNECT) and at the create's own handle grant (PORT_ALL_ACCESS), so
/// the session manager — LocalSystem's — connects and any other user's connect is refused before
/// its request is queued.
pub fn descriptor() -> [u8; DESCRIPTOR_LEN] {
    let mut bytes = [0u8; DESCRIPTOR_LEN];
    // The header: revision 1, the control, then the owner, group, SACL and DACL offsets.
    bytes[0] = 1;
    bytes[2..4].copy_from_slice(&CONTROL.to_le_bytes());
    bytes[4..8].copy_from_slice(&(OWNER_AT as u32).to_le_bytes());
    bytes[16..20].copy_from_slice(&(DACL_AT as u32).to_le_bytes());
    // The DACL: revision 2, its size, one ACE, then the ACE — an allow of PORT_ALL_ACCESS to
    // LocalSystem.
    let dacl = &mut bytes[DACL_AT..DACL_AT + DACL_LEN];
    dacl[0] = 2;
    dacl[2..4].copy_from_slice(&(DACL_LEN as u16).to_le_bytes());
    dacl[4..6].copy_from_slice(&1u16.to_le_bytes());
    let ace = &mut dacl[8..];
    ace[2..4].copy_from_slice(&(ACE_LEN as u16).to_le_bytes());
    ace[4..8].copy_from_slice(&PORT_ALL_ACCESS.to_le_bytes());
    ace[8..].copy_from_slice(&LOCAL_SYSTEM);
    // The owner: LocalSystem.
    bytes[OWNER_AT..].copy_from_slice(&LOCAL_SYSTEM);
    bytes
}

/// A process's identity past its client id: the id and the process's creation time (a FILETIME,
/// read through ProcessTimes). A client id alone does not name a process — ids go back to the
/// table when their process ends and a later process takes one — so the creation time is what
/// tells the process from the impostor a recycled id brings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    /// The process's client id.
    pub process: u32,
    /// The process's creation time.
    pub created: u64,
}

/// Whether a connection request from the process `sender` may be accepted: only the session
/// manager's — the process that started winlogon, its parent `parent`, the same process by id
/// and creation time. A recycled id's impostor — the id the same, the creation time not — is
/// refused. None on either side (the parent could not be read at the start, the sender's process
/// could not be opened at the connect) refuses every connect: the gate fails closed.
pub fn connect_allowed(sender: Option<Identity>, parent: Option<Identity>) -> bool {
    match (sender, parent) {
        (Some(sender), Some(parent)) => sender == parent,
        _ => false,
    }
}

/// STATUS_REPLY_MESSAGE_MISMATCH: the client's connect is no longer waiting — the client gave up
/// (its wait ended by its termination), so the record is gone.
pub const STATUS_REPLY_MESSAGE_MISMATCH: u32 = 0xC000_021F;
/// STATUS_INVALID_CID: the client's thread is gone.
pub const STATUS_INVALID_CID: u32 = 0xC000_000B;
/// STATUS_PORT_DISCONNECTED: the client's port is gone (an accept whose client port closed).
pub const STATUS_PORT_DISCONNECTED: u32 = 0xC000_0037;
/// STATUS_INVALID_PARAMETER: a completion with no client waiting — the client gave up between the
/// accept and the completion.
pub const STATUS_INVALID_PARAMETER: u32 = 0xC000_000D;

/// Whether a failed answer to a connection request means the client went away before it was
/// answered — its connect abandoned, its thread or port gone. Benign for the serve loop, which
/// reports it and goes on instead of leaving the port: a client that connects and then terminates
/// must not take the port down with it. The completion's STATUS_INVALID_PARAMETER is this loop's
/// only source of that status — the completion happens once, right after the accept, so it means
/// the client gave up in between.
pub fn gone_away(status: u32) -> bool {
    matches!(
        status,
        STATUS_REPLY_MESSAGE_MISMATCH
            | STATUS_INVALID_CID
            | STATUS_PORT_DISCONNECTED
            | STATUS_INVALID_PARAMETER
    )
}

/// The report of a refused connection: `winlogon: connection from process <pid> refused`.
pub fn connection_refused(sender: u32) -> ConnectionRefused {
    ConnectionRefused { sender }
}

/// winlogon's report of a connection request it refused.
pub struct ConnectionRefused {
    sender: u32,
}

impl fmt::Display for ConnectionRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "winlogon: connection from process {} refused",
            self.sender
        )
    }
}

/// The report of a connection request whose client went away before it was answered:
/// `winlogon: connection from process <pid> gone (<status>)`.
pub fn connection_gone(sender: u32, status: u32) -> ConnectionGone {
    ConnectionGone { sender, status }
}

/// winlogon's report of a connection request it could not answer because the client went away.
pub struct ConnectionGone {
    sender: u32,
    status: u32,
}

impl fmt::Display for ConnectionGone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "winlogon: connection from process {} gone ({:#010x})",
            self.sender, self.status
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The descriptor's bytes, byte for byte against the shared layout builders: a self-relative
    /// header, the DACL of one allow ACE of PORT_ALL_ACCESS to S-1-5-18, the owner S-1-5-18.
    #[test]
    fn the_descriptor_is_the_shared_layout() {
        let system = rtl::testing::sec::sid(5, &[18]);
        assert_eq!(system, LOCAL_SYSTEM);
        let expected = rtl::testing::sec::sd(
            &system,
            &[rtl::testing::sec::allowed(PORT_ALL_ACCESS, &system)],
        );
        assert_eq!(descriptor().as_slice(), expected.as_slice());
        assert_eq!(descriptor().len(), 60);
    }

    /// The descriptor's parts sit at their offsets: the DACL at 20, the owner at 48, the ACE's
    /// mask PORT_ALL_ACCESS over LocalSystem's SID.
    #[test]
    fn the_descriptors_parts_are_at_their_offsets() {
        let bytes = descriptor();
        assert_eq!(&bytes[0..4], &[1, 0, 0x04, 0x80]);
        assert_eq!(&bytes[4..8], &48u32.to_le_bytes(), "the owner's offset");
        assert_eq!(&bytes[8..16], &[0; 8], "no group, no SACL");
        assert_eq!(&bytes[16..20], &20u32.to_le_bytes(), "the DACL's offset");
        assert_eq!(
            &bytes[20..28],
            &[2, 0, 28, 0, 1, 0, 0, 0],
            "the DACL's header"
        );
        assert_eq!(&bytes[28..32], &[0, 0, 20, 0], "the ACE's header");
        assert_eq!(
            &bytes[32..36],
            &PORT_ALL_ACCESS.to_le_bytes(),
            "the ACE's mask"
        );
        assert_eq!(&bytes[36..48], &LOCAL_SYSTEM, "the ACE's SID");
        assert_eq!(&bytes[48..60], &LOCAL_SYSTEM, "the owner");
    }

    /// The gate: only the session manager's connect is accepted — the same process by id and
    /// creation time. A recycled id's impostor (the id the same, the creation time not) is
    /// refused, and so is every connect when either side could not be read.
    #[test]
    fn only_the_session_managers_connect_is_accepted() {
        const SMSS: u32 = 0x24;
        const CREATED: u64 = 0x0123_4567_89AB_CDEF;
        let smss = Identity {
            process: SMSS,
            created: CREATED,
        };
        assert!(connect_allowed(Some(smss), Some(smss)));
        assert!(
            !connect_allowed(
                Some(Identity {
                    process: 0x28,
                    created: CREATED
                }),
                Some(smss)
            ),
            "another process"
        );
        assert!(
            !connect_allowed(
                Some(Identity {
                    process: SMSS,
                    created: CREATED + 1
                }),
                Some(smss)
            ),
            "a recycled id's impostor: the id the same, the creation time not"
        );
        assert!(!connect_allowed(None, Some(smss)), "the sender unread");
        assert!(!connect_allowed(Some(smss), None), "the parent unread");
        assert!(!connect_allowed(None, None), "both unread");
    }

    /// The report of a refused connection.
    #[test]
    fn the_refusal_report_is_the_debug_line() {
        assert_eq!(
            connection_refused(0x28).to_string(),
            "winlogon: connection from process 40 refused\n"
        );
    }

    /// The gone-away answers: a client that gave up before its request was answered — its connect
    /// abandoned, its thread or port gone, its completion with no client waiting — is benign;
    /// any other failure is not.
    #[test]
    fn a_gone_client_s_answer_is_benign() {
        assert!(gone_away(STATUS_REPLY_MESSAGE_MISMATCH));
        assert!(gone_away(STATUS_INVALID_CID));
        assert!(gone_away(STATUS_PORT_DISCONNECTED));
        assert!(gone_away(STATUS_INVALID_PARAMETER));
        assert!(!gone_away(0), "a succeeded answer");
        assert!(!gone_away(0xC000_0022), "STATUS_ACCESS_DENIED is not this");
        assert!(
            !gone_away(0xC000_0041),
            "STATUS_PORT_CONNECTION_REFUSED is not this"
        );
    }

    /// The report of a connection whose client went away.
    #[test]
    fn the_gone_report_is_the_debug_line() {
        assert_eq!(
            connection_gone(0x28, STATUS_REPLY_MESSAGE_MISMATCH).to_string(),
            "winlogon: connection from process 40 gone (0xc000021f)\n"
        );
    }
}
