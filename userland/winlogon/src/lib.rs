//! winlogon's one piece of logic: the announcement it makes at its start, on the debugger's
//! channel (DbgPrint), as smss reports its own command line. The program itself (src/main.rs) is a
//! native image that prints it and then waits for ever.

#![cfg_attr(not(test), no_std)]

use core::fmt;

use native::Wide;

/// The announcement winlogon makes at its start: its command line, as smss reports its own.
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

#[cfg(test)]
mod tests {
    use super::announcement;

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
}
