//! winlogon's pieces of logic: the announcement it makes at its start, the report it makes when
//! the session manager's Initial Command request arrives on its port, the reports of the logon
//! token it applies to the session's process once the GINA answers a logon (the token's user, its
//! groups and its logon session's id, read back through the token itself), the seam to the
//! GINA ([`gina`]): the registry read that names the GINA DLL, the version negotiation, and the
//! reports of the GINA's answers, the SAS handling ([`sas`]): the datagram the kernel sends the
//! port for a Ctrl+Alt+Del chord, decoded and routed by the logon state, the port's security
//! ([`connect`]): the security descriptor the port is created with and the gate that accepts only
//! the session manager's connection, and the shell hand-off ([`shell`]): the Initial Command's
//! shell started in session 0 once the logon token is applied — all on the debugger's channel
//! (DbgPrint), as smss reports its own command line. The program itself (src/main.rs) is a Win32
//! image that prints them and serves the port.

#![cfg_attr(not(test), no_std)]

pub mod connect;
pub mod gina;
pub mod sas;
pub mod shell;

use core::fmt;

use native::token::SidText;
use native::Wide;

/// winlogon's announcement at its start: its command line, as smss reports its own.
pub fn announcement(command_line: &[u16]) -> Announcement<'_> {
    Announcement { command_line }
}

/// winlogon's announcement: `winlogon: command line: <the command line>`, line-ended.
pub struct Announcement<'a> {
    command_line: &'a [u16],
}

impl fmt::Display for Announcement<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: command line: {}\n", Wide(self.command_line))
    }
}

/// The report winlogon makes when the Initial Command's request arrives on its port: the command
/// line the datagram carried, as bytes.
pub fn initial_command(command: &[u8]) -> InitialCommand<'_> {
    InitialCommand { command }
}

/// winlogon's report of the Initial Command it received: `winlogon: Initial Command received:
/// <the command line>`, line-ended.
pub struct InitialCommand<'a> {
    command: &'a [u8],
}

impl fmt::Display for InitialCommand<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "winlogon: Initial Command received: {}\n",
            Ascii(self.command)
        )
    }
}

/// ASCII bytes shown as text.
struct Ascii<'a>(&'a [u8]);

impl fmt::Display for Ascii<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &byte in self.0 {
            fmt::Write::write_char(f, char::from(byte))?;
        }
        Ok(())
    }
}

/// The token information classes the logon report reads back: TokenUser, TokenGroups and
/// TokenStatistics.
pub const TOKEN_USER: u32 = 1;
pub const TOKEN_GROUPS: u32 = 2;
pub const TOKEN_STATISTICS: u32 = 10;

/// The room of the buffer a token information answer is read into: TokenGroups of the eight-group
/// logon takes the most.
pub const ANSWER_ROOM: usize = 256;

/// TOKEN_GROUPS's answer: its first word is the groups' count; none when the answer is short.
pub fn groups_count(answer: &[u8]) -> Option<u32> {
    answer
        .get(..4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
}

/// TOKEN_STATISTICS' answer: the AuthenticationId's low part, the word at offset 8 (the TokenId is
/// the one before it); none when the answer is short.
pub fn authentication_id(answer: &[u8]) -> Option<u32> {
    answer
        .get(8..12)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
}

/// The report of the logon token's application to the session's process, answered `status`:
/// `winlogon: logon token applied (0x00000000)` on success, `winlogon: logon token not applied
/// ({status:#010x})` on a refusal.
pub fn logon_applied(status: u32) -> LogonApplied {
    LogonApplied { status }
}

/// winlogon's report of the logon token application's answer.
pub struct LogonApplied {
    status: u32,
}

impl fmt::Display for LogonApplied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.status == 0 {
            write!(f, "winlogon: logon token applied (0x00000000)\n")
        } else {
            write!(
                f,
                "winlogon: logon token not applied ({:#010x})\n",
                self.status
            )
        }
    }
}

/// The report of an applied token that could not be read back: `winlogon: token not read
/// (<status>)`. The application itself succeeded; only the report of its contents failed.
pub fn token_not_read(status: u32) -> TokenNotRead {
    TokenNotRead { status }
}

/// winlogon's report of its own token's read-back that failed.
pub struct TokenNotRead {
    status: u32,
}

impl fmt::Display for TokenNotRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: token not read ({:#010x})\n", self.status)
    }
}

/// The report of the applied token's user, `sid` its TOKEN_USER answer's SID bytes:
/// `winlogon: token user: S-1-5-…`.
pub fn token_user(sid: &[u8]) -> TokenUser<'_> {
    TokenUser { sid }
}

/// winlogon's report of the applied token's user.
pub struct TokenUser<'a> {
    sid: &'a [u8],
}

impl fmt::Display for TokenUser<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: token user: {}\n", SidText(self.sid))
    }
}

/// The report of the applied token's groups: `winlogon: token groups: <count>`.
pub fn token_groups(count: u32) -> TokenGroups {
    TokenGroups { count }
}

/// winlogon's report of the applied token's groups.
pub struct TokenGroups {
    count: u32,
}

impl fmt::Display for TokenGroups {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: token groups: {}\n", self.count)
    }
}

/// The report of the applied token's logon session's id (its AuthenticationId's low part):
/// `winlogon: token logon id: 0x0000c1a5`.
pub fn token_logon_id(id: u32) -> TokenLogonId {
    TokenLogonId { id }
}

/// winlogon's report of the applied token's logon session's id.
pub struct TokenLogonId {
    id: u32,
}

impl fmt::Display for TokenLogonId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "winlogon: token logon id: {:#010x}\n", self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        announcement,
        authentication_id,
        groups_count,
        initial_command,
        logon_applied,
        token_groups,
        token_logon_id,
        token_not_read,
        token_user,
    };

    /// `text` as UTF-16 units.
    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn the_announcement_is_the_command_line() {
        assert_eq!(
            announcement(&units(r"WINNT\system32\winlogon.exe")).to_string(),
            "winlogon: command line: WINNT\\system32\\winlogon.exe\n"
        );
    }

    #[test]
    fn the_announcement_of_an_empty_command_line() {
        assert_eq!(announcement(&[]).to_string(), "winlogon: command line: \n");
    }

    /// The report of the Initial Command received: the datagram's bytes as text, line-ended.
    #[test]
    fn the_initial_command_report_is_the_received_command_line() {
        assert_eq!(
            initial_command(br"C:\WINNT\System32\userinit.exe").to_string(),
            "winlogon: Initial Command received: C:\\WINNT\\System32\\userinit.exe\n"
        );
        assert_eq!(
            initial_command(b"").to_string(),
            "winlogon: Initial Command received: \n"
        );
    }

    /// The token answers' parsers: TokenGroups' count is the first word, TokenStatistics'
    /// AuthenticationId's low part the word at offset 8, and a short answer gives none.
    #[test]
    fn the_token_answers_parse() {
        let mut groups = 8u32.to_le_bytes().to_vec();
        groups.extend_from_slice(&[0; 196]);
        assert_eq!(groups_count(&groups), Some(8));
        assert_eq!(groups_count(&[8, 0, 0]), None);
        let mut statistics = vec![0u8; 56];
        statistics[0..4].copy_from_slice(&0x0002_0001u32.to_le_bytes());
        statistics[8..12].copy_from_slice(&0x0000_C1A5u32.to_le_bytes());
        assert_eq!(authentication_id(&statistics), Some(0x0000_C1A5));
        assert_eq!(authentication_id(&statistics[..8]), None);
    }

    /// The logon reports: the application's answer, and the applied token's user (its SID as
    /// text), its groups' count and its logon session's id.
    #[test]
    fn the_logon_reports_are_the_debug_lines() {
        assert_eq!(
            logon_applied(0).to_string(),
            "winlogon: logon token applied (0x00000000)\n"
        );
        assert_eq!(
            logon_applied(0xC000_0061).to_string(),
            "winlogon: logon token not applied (0xc0000061)\n"
        );
        let account: Vec<u8> = [
            &[1u8, 5, 0, 0, 0, 0, 0, 5][..],
            &21u32.to_le_bytes(),
            &0x3B8F_43D1u32.to_le_bytes(),
            &0x6A21_9C0Eu32.to_le_bytes(),
            &0x2E57_B6A9u32.to_le_bytes(),
            &1000u32.to_le_bytes(),
        ]
        .concat();
        assert_eq!(
            token_user(&account).to_string(),
            "winlogon: token user: S-1-5-21-999244753-1780587534-777500329-1000\n"
        );
        assert_eq!(token_groups(8).to_string(), "winlogon: token groups: 8\n");
        assert_eq!(
            token_logon_id(0x0000_C1A5).to_string(),
            "winlogon: token logon id: 0x0000c1a5\n"
        );
        assert_eq!(
            token_not_read(0xC000_0022).to_string(),
            "winlogon: token not read (0xc0000022)\n"
        );
    }
}
