//! winlogon's pieces of logic: the announcement it makes at its start, the report it makes when
//! the session manager's Initial Command request arrives on its port, and the seam to the GINA
//! ([`gina`]): the registry read that names the GINA DLL, the version negotiation, and the reports
//! of the GINA's answers — all on the debugger's channel (DbgPrint), as smss reports its own
//! command line. The program itself (src/main.rs) is a Win32 image that prints them and serves
//! the port.

#![cfg_attr(not(test), no_std)]

pub mod gina;

use core::fmt;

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

#[cfg(test)]
mod tests {
    use super::{announcement, initial_command};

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
}
