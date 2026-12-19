//! winlogon's SAS handling: the datagram the kernel sends winlogon's port when the console's
//! key-event stream yields the Ctrl+Alt+Del chord, decoded ([`message`]), and the state-gated
//! routing of the SAS to the GINA's Wlx*SAS dispatch ([`route`]). For the stub's auto-logon flow a
//! SAS is valid only in the logged-on state, where it goes to the GINA's WlxLoggedOnSAS; before
//! the logon the ruled response applies — WLX_SAS_ACTION_NONE, reported, with no GINA call. The
//! reports are on the debugger's channel, as the GINA's other answers are.

use core::fmt;

use crate::gina::action_name;

/// The tag a SAS datagram's first data byte carries (the kernel's tag), telling it from another
/// message on the port — the Initial Command's request, whose data is the command line's bytes.
pub const SAS_TAG: u8 = 1;

/// LPC_CONNECTION_REQUEST: a connection request's message kind on the port, as the datagram's
/// kind is LPC_DATAGRAM.
pub const CONNECTION_REQUEST: u16 = 10;

/// LPC_DATAGRAM: a datagram's message kind.
pub const DATAGRAM: u16 = 3;

/// The System process's id: the kernel stamps the SAS datagrams it routes with the System
/// process's CLIENT_ID (a system thread has no current process of its own).
pub const SYSTEM_PROCESS: u32 = 8;

/// WLX_SAS_TYPE_CTRL_ALT_DEL: the SAS type the Ctrl+Alt+Del chord carries.
pub const WLX_SAS_TYPE_CTRL_ALT_DEL: u32 = 1;

/// WLX_SAS_ACTION_NONE: the ruled response to a SAS before the logon.
pub const WLX_SAS_ACTION_NONE: i32 = 2;

/// The SAS a datagram's data carries: its first byte the tag, its second the SAS type; None for
/// any other message on the port.
pub fn message(data: &[u8]) -> Option<u32> {
    match data {
        [SAS_TAG, sas_type, ..] => Some(u32::from(*sas_type)),
        _ => None,
    }
}

/// The logon state a SAS can arrive in, for the stub's auto-logon flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogonState {
    /// Before the logon: the GINA has not answered the logon attempt with a logon.
    BeforeLogon,
    /// Logged on: the logon attempt was answered with a logon.
    LoggedOn,
}

/// Where a SAS goes: to the GINA's WlxLoggedOnSAS, or the ruled response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Routing {
    /// To the GINA's WlxLoggedOnSAS: the logged-on state's SAS.
    LoggedOnSas,
    /// The ruled response: no GINA call, WLX_SAS_ACTION_NONE reported.
    RuledNone,
}

/// The state-gated routing: a SAS is valid only in the logged-on state for the stub's auto-logon
/// flow; before the logon the ruled response applies.
pub fn route(state: LogonState) -> Routing {
    match state {
        LogonState::LoggedOn => Routing::LoggedOnSas,
        LogonState::BeforeLogon => Routing::RuledNone,
    }
}

/// What a datagram on the port is: a SAS the kernel routed, the Initial Command from the accepted
/// client, or nothing to answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Datagram {
    /// A SAS: its type.
    Sas(u32),
    /// The accepted connection's client sent the Initial Command.
    InitialCommand,
    /// Anything else: dropped unanswered.
    Dropped,
}

/// Classify a datagram by its message kind, its sender's process, the accepted connection's client
/// process (`connected_client`, none before one is accepted) and its data. A SAS is one only
/// when the kind is LPC_DATAGRAM and the sender is the System process — the kernel stamps its own
/// datagrams with the System process's CLIENT_ID, so a datagram claiming the SAS tag from any other
/// sender is dropped. The Initial Command is one only from the accepted connection's client
/// process; any other datagram is dropped, so it never reaches the logon flow.
pub fn datagram(
    kind: u16,
    sender_process: u32,
    connected_client: Option<u32>,
    data: &[u8],
) -> Datagram {
    if kind != DATAGRAM {
        return Datagram::Dropped;
    }
    if sender_process == SYSTEM_PROCESS {
        return match message(data) {
            Some(sas_type) => Datagram::Sas(sas_type),
            None => Datagram::Dropped,
        };
    }
    if Some(sender_process) == connected_client {
        return Datagram::InitialCommand;
    }
    Datagram::Dropped
}

/// A SAS type's name, for the report.
pub fn sas_type_name(sas_type: u32) -> &'static str {
    match sas_type {
        WLX_SAS_TYPE_CTRL_ALT_DEL => "CTRL_ALT_DEL",
        _ => "UNKNOWN",
    }
}

/// The report of a SAS received on the port: `winlogon: SAS received: CTRL_ALT_DEL (1)`.
pub fn sas_received(sas_type: u32) -> SasReceived {
    SasReceived { sas_type }
}

/// winlogon's report of a SAS received.
pub struct SasReceived {
    sas_type: u32,
}

impl fmt::Display for SasReceived {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "winlogon: SAS received: {} ({})",
            sas_type_name(self.sas_type),
            self.sas_type
        )
    }
}

/// The report of the ruled response to a SAS before the logon: `winlogon: SAS before logon: NONE
/// (2)`.
pub fn sas_before_logon(action: i32) -> SasBeforeLogon {
    SasBeforeLogon { action }
}

/// winlogon's report of the ruled response to a SAS that arrived before the logon.
pub struct SasBeforeLogon {
    action: i32,
}

impl fmt::Display for SasBeforeLogon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "winlogon: SAS before logon: {} ({})",
            action_name(self.action),
            self.action
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The datagram's decode: the tag and a type give the SAS, anything else (the Initial
    /// Command's request among them) gives none.
    #[test]
    fn the_sas_message_decodes_by_its_tag() {
        assert_eq!(message(&[SAS_TAG, 1]), Some(WLX_SAS_TYPE_CTRL_ALT_DEL));
        assert_eq!(message(&[SAS_TAG, 0]), Some(0));
        assert_eq!(
            message(&[SAS_TAG, 1, 0, 0]),
            Some(1),
            "room past the type is fine"
        );
        assert_eq!(message(&[SAS_TAG]), None, "no type byte");
        assert_eq!(message(b"C:\\WINNT\\System32\\userinit.exe"), None);
        assert_eq!(message(b""), None);
    }

    /// The routing: only the logged-on state's SAS goes to the GINA's WlxLoggedOnSAS; before the
    /// logon the ruled response applies.
    #[test]
    fn the_routing_is_gated_on_the_logon_state() {
        assert_eq!(route(LogonState::LoggedOn), Routing::LoggedOnSas);
        assert_eq!(route(LogonState::BeforeLogon), Routing::RuledNone);
    }

    /// A SAS datagram is only the kernel's: System-stamped with the tag it routes as the SAS; a
    /// SAS-tagged datagram from any other client, a System datagram without the tag, and a
    /// non-datagram kind are all dropped.
    #[test]
    fn the_sas_datagram_is_only_the_kernels() {
        assert_eq!(
            datagram(DATAGRAM, SYSTEM_PROCESS, None, &[SAS_TAG, 1]),
            Datagram::Sas(WLX_SAS_TYPE_CTRL_ALT_DEL)
        );
        assert_eq!(
            datagram(DATAGRAM, 0x24, None, &[SAS_TAG, 1]),
            Datagram::Dropped,
            "a non-System client id is refused"
        );
        assert_eq!(
            datagram(DATAGRAM, SYSTEM_PROCESS, None, b"not a sas"),
            Datagram::Dropped,
            "no tag, no SAS"
        );
        assert_eq!(
            datagram(CONNECTION_REQUEST, SYSTEM_PROCESS, None, &[SAS_TAG, 1]),
            Datagram::Dropped,
            "not a datagram kind"
        );
    }

    /// The Initial Command is only the accepted connection's client's datagram; any other sender
    /// — no connection accepted, or another process — is dropped, so a bogus Initial Command never
    /// reaches the logon flow.
    #[test]
    fn the_initial_command_is_only_the_accepted_clients() {
        const SMSS: u32 = 0x24;
        let command = br"C:\WINNT\System32\userinit.exe";
        assert_eq!(
            datagram(DATAGRAM, SMSS, Some(SMSS), command),
            Datagram::InitialCommand
        );
        assert_eq!(
            datagram(DATAGRAM, SMSS, None, command),
            Datagram::Dropped,
            "no connection accepted yet"
        );
        assert_eq!(
            datagram(DATAGRAM, 0x28, Some(SMSS), command),
            Datagram::Dropped,
            "another process's datagram"
        );
    }

    /// The reports: the SAS received, and the ruled response before the logon.
    #[test]
    fn the_reports_are_the_debug_lines() {
        assert_eq!(
            sas_received(WLX_SAS_TYPE_CTRL_ALT_DEL).to_string(),
            "winlogon: SAS received: CTRL_ALT_DEL (1)\n"
        );
        assert_eq!(
            sas_received(200).to_string(),
            "winlogon: SAS received: UNKNOWN (200)\n"
        );
        assert_eq!(
            sas_before_logon(WLX_SAS_ACTION_NONE).to_string(),
            "winlogon: SAS before logon: NONE (2)\n"
        );
    }
}
