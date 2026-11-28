//! The prompt and its `$` codes, the local time as the US format shows it (`$D`, `$T`, `%DATE%`,
//! `%TIME%`), and a drive's hidden current-directory variable.

use core::fmt;

use crate::{fold, Text, DOLLAR, EQUALS, VERSION};

/// The local time, as GetLocalTime gives it: what `$D` and `$T` show.
#[derive(Clone, Copy, Default)]
pub struct Time {
    pub year: u16,
    pub month: u16,
    /// 0 for Sunday to 6 for Saturday.
    pub weekday: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub milliseconds: u16,
}

/// The days' names as the US short date shows them, from Sunday.
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// The date as `$D` (and `%DATE%`) show it in the US format: `Tue 11/03/2026`.
pub struct Date<'a>(pub &'a Time);

impl fmt::Display for Date<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let time = self.0;
        let weekday = WEEKDAYS
            .get(usize::from(time.weekday))
            .copied()
            .unwrap_or("???");
        write!(
            f,
            "{weekday} {:02}/{:02}/{:04}",
            time.month, time.day, time.year
        )
    }
}

/// The time as `$T` (and `%TIME%`) show it in the US format, to the hundredth: `18:31:59.12`,
/// an hour below 10 after a space (` 9:05:03.00`).
pub struct Clock<'a>(pub &'a Time);

impl fmt::Display for Clock<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let time = self.0;
        write!(
            f,
            "{:2}:{:02}:{:02}.{:02}",
            time.hour,
            time.minute,
            time.second,
            time.milliseconds / 10
        )
    }
}

/// The prompt: `text` (the PROMPT variable, or [`DEFAULT_PROMPT`](crate::DEFAULT_PROMPT)) with its
/// `$` codes replaced, as `prompt /?` lists them: `$A` &, `$B` |, `$C` (, `$D` the date, `$E`
/// escape, `$F` ), `$G` >, `$H` a backspace (the character before erased), `$L` <, `$N` the drive,
/// `$P` the drive and path, `$Q` =, `$S` a space, `$T` the time, `$V` the version, `$_` CR LF, `$$`
/// $; with command extensions, `$+` (a `+` per directory `pushd` saved) and `$M` (a network drive's
/// remote name: none). Any other code ends the prompt; a `$` that ends the text shows nothing.
pub struct Prompt<'a> {
    pub text: &'a [u16],
    /// The current directory, empty when it cannot be read.
    pub directory: &'a [u16],
    pub time: &'a Time,
    /// How many directories `pushd` saved: `$+` shows a `+` for each.
    pub depth: usize,
}

impl fmt::Display for Prompt<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = self.text;
        while !text.is_empty() {
            let literal = text
                .iter()
                .position(|&unit| unit == DOLLAR)
                .unwrap_or(text.len());
            Text(&text[..literal]).fmt(f)?;
            text = &text[literal..];
            let Some(&code) = text.get(1) else {
                break;
            };
            text = &text[2..];
            match u8::try_from(fold(code)).unwrap_or(0) {
                b'A' => f.write_str("&")?,
                b'B' => f.write_str("|")?,
                b'C' => f.write_str("(")?,
                b'D' => Date(self.time).fmt(f)?,
                b'E' => f.write_str("\u{1B}")?,
                b'F' => f.write_str(")")?,
                b'G' => f.write_str(">")?,
                b'H' => f.write_str("\u{8} \u{8}")?,
                b'L' => f.write_str("<")?,
                b'N' => Text(drive(self.directory)).fmt(f)?,
                b'P' => Text(self.directory).fmt(f)?,
                b'Q' => f.write_str("=")?,
                b'S' => f.write_str(" ")?,
                b'T' => Clock(self.time).fmt(f)?,
                b'V' => f.write_str(VERSION)?,
                b'_' => f.write_str("\r\n")?,
                b'$' => f.write_str("$")?,
                b'+' => (0..self.depth).try_for_each(|_| f.write_str("+"))?,
                // An unknown code ends the prompt: what follows it is not shown.
                _ => break,
            }
        }
        Ok(())
    }
}

/// The name of the hidden variable that keeps the current directory of `directory`'s drive: `=`,
/// the drive's letter upper-cased, `:` (`=C:` for `c:\x`). None for a path without a drive (a UNC
/// path).
pub fn drive_variable(directory: &[u16]) -> Option<[u16; 3]> {
    match directory {
        [letter, colon, ..] if *colon == u16::from(b':') && *letter < 0x80 => {
            let letter = (*letter as u8).to_ascii_uppercase();
            letter
                .is_ascii_alphabetic()
                .then_some([EQUALS, u16::from(letter), *colon])
        }
        _ => None,
    }
}

/// The drive letter a directory starts with (`C` of `C:\WINNT`): nothing for a path without one.
fn drive(directory: &[u16]) -> &[u16] {
    match directory {
        [letter, colon, ..] if *colon == u16::from(b':') => core::slice::from_ref(letter),
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{wide, TIME};
    use crate::{DEFAULT_PROMPT, EQUALS};

    fn prompt(text: &str, directory: &str, time: &Time) -> String {
        Prompt {
            text: &wide(text),
            directory: &wide(directory),
            time,
            depth: 0,
        }
        .to_string()
    }

    #[test]
    fn the_default_prompt_is_the_directory_then_a_greater_than() {
        assert_eq!(
            prompt(DEFAULT_PROMPT, "C:\\WINNT\\system32", &TIME),
            "C:\\WINNT\\system32>"
        );
        assert_eq!(prompt(DEFAULT_PROMPT, "", &TIME), ">");
    }

    #[test]
    fn the_prompt_s_codes() {
        assert_eq!(
            prompt("$a$b$c$e$f$g$l$q$s$_$$$h", "C:\\", &TIME),
            "&|(\u{1B})><= \r\n$\u{8} \u{8}"
        );
        assert_eq!(prompt("$N:$p", "D:\\x", &TIME), "D:D:\\x");
        assert_eq!(prompt("$n", "\\\\server\\share", &TIME), "");
        assert_eq!(prompt("$v", "C:\\", &TIME), "F2K [Version 5.00.2195]");
        assert_eq!(prompt("$+$m", "C:\\", &TIME), "");
        // An unknown code ends the prompt; a `$` at its end shows nothing.
        assert_eq!(prompt("[a$xb]", "C:\\", &TIME), "[a");
        assert_eq!(prompt("[c]$", "C:\\", &TIME), "[c]");
        assert_eq!(prompt("caf\u{e9} $G", "C:\\", &TIME), "caf\u{e9} >");
    }

    #[test]
    fn the_prompt_s_date_and_time_are_us() {
        assert_eq!(prompt("$D $T", "C:\\", &TIME), "Tue 11/03/2026 18:31:59.12");
        let morning = Time {
            hour: 9,
            minute: 5,
            second: 3,
            milliseconds: 7,
            weekday: 0,
            month: 1,
            day: 4,
            ..TIME
        };
        assert_eq!(
            prompt("$d$t", "C:\\", &morning),
            "Sun 01/04/2026 9:05:03.00"
        );
    }

    #[test]
    fn a_drive_s_hidden_variable() {
        assert_eq!(drive_variable(&wide("c:\\x")), Some([EQUALS, 0x43, 0x3A]));
        assert_eq!(drive_variable(&wide("Z:")), Some([EQUALS, 0x5A, 0x3A]));
        assert_eq!(drive_variable(&wide("\\\\srv\\share")), None);
        assert_eq!(drive_variable(&wide("1:\\")), None);
    }
}
