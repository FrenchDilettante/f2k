//! The units a line is read by: blanks and delimiters, trimming, names compared whatever their
//! case, and UTF-16 text shown.

use core::fmt;

use crate::TooLong;

pub(crate) const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;
pub(crate) const PERCENT: u16 = b'%' as u16;
pub(crate) const EQUALS: u16 = b'=' as u16;
pub(crate) const QUOTE: u16 = b'"' as u16;
pub(crate) const AT: u16 = b'@' as u16;
pub(crate) const DOLLAR: u16 = b'$' as u16;

/// The unit that separates a block's lines once they are read (see [`syntax`]): a line feed,
/// which no line read holds.
pub(crate) const LF: u16 = b'\n' as u16;

/// Whether `unit` separates words: a space or a tab, or the line feed between a block's lines.
pub(crate) fn is_blank(unit: u16) -> bool {
    unit == SPACE || unit == TAB || unit == LF
}

/// Whether `unit` separates words as cmd's delimiters do: a blank, `,`, `;` or `=`.
pub(crate) fn is_delimiter(unit: u16) -> bool {
    is_blank(unit) || unit == u16::from(b',') || unit == u16::from(b';') || unit == EQUALS
}

/// Whether `unit` ends a built-in command's word: a delimiter, or one of the characters Windows'
/// cmd splits its internal commands' names at, `+` `/` `[` `]` `(` and `.` `\` `:`, so that
/// `cd..`, `cd\` and `cd/` are `cd` and its argument.
pub(crate) fn ends_word(unit: u16) -> bool {
    is_delimiter(unit) || b"+/[](.\\:".iter().any(|&byte| unit == u16::from(byte))
}

/// Whether `unit`, outside quotes, ends a program's word: a delimiter, or `/` (`cmd/c` runs `cmd`
/// with `/c`, as Windows 2000's cmd reads it).
pub(crate) fn ends_program(unit: u16) -> bool {
    is_delimiter(unit) || unit == u16::from(b'/')
}

/// Whether `unit`, right after `echo`, separates it from its text: a blank, or one of the
/// characters Windows' cmd lets `echo` run into (`echo.`, `echo:`, `echo(`...), the one that is
/// not printed.
pub(crate) fn ends_echo(unit: u16) -> bool {
    is_blank(unit) || b".,;=:/\\([]+".iter().any(|&byte| unit == u16::from(byte))
}

/// `text` without its leading blanks.
pub fn skip_blanks(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|&unit| !is_blank(unit))
        .unwrap_or(text.len());
    &text[start..]
}

/// `text` without its trailing blanks.
pub(crate) fn trim_end(text: &[u16]) -> &[u16] {
    let end = text
        .iter()
        .rposition(|&unit| !is_blank(unit))
        .map_or(0, |last| last + 1);
    &text[..end]
}

/// `text` without the blanks around it.
pub(crate) fn trim_blanks(text: &[u16]) -> &[u16] {
    trim_end(skip_blanks(text))
}

/// A line as read, without its line break (CR LF, or the part of it there is). A line feed a `^`
/// escapes stays: it is the line's own, read from the empty line after a `^` that ended it (`set
/// LF=^`, see [`syntax::line_end`](crate::syntax::line_end)).
pub fn without_break(line: &[u16]) -> &[u16] {
    let end = line
        .iter()
        .rposition(|&unit| unit != u16::from(b'\r') && unit != u16::from(b'\n'))
        .map_or(0, |last| last + 1);
    let carets = line[..end]
        .iter()
        .rev()
        .take_while(|&&unit| unit == u16::from(b'^'))
        .count();
    if carets % 2 == 1 && line.get(end) == Some(&LF) {
        return &line[..end + 1];
    }
    &line[..end]
}

/// A line as read, without its line break and the blanks around it.
pub fn trim(line: &[u16]) -> &[u16] {
    trim_blanks(without_break(line))
}

/// `unit` upper-cased when it is an ASCII letter: how variable names compare. cmd's own compares
/// (variable names, labels, switches, extensions, paths) are its C runtime's (`_wcsicmp`), not
/// NT's upcase rule (`rtl::text`), so they stay apart from it; no capture has a non-ASCII name yet.
pub(crate) fn fold(unit: u16) -> u16 {
    if (u16::from(b'a')..=u16::from(b'z')).contains(&unit) {
        unit - 32
    } else {
        unit
    }
}

/// Whether two names are the same, ignoring the case of ASCII letters.
pub(crate) fn same_name(a: &[u16], b: &[u16]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&a, &b)| fold(a) == fold(b))
}

/// Whether `word` is `name` (lowercase ASCII), ignoring case.
pub(crate) fn is_named(word: &[u16], name: &str) -> bool {
    word.len() == name.len()
        && word.iter().zip(name.bytes()).all(|(&unit, byte)| {
            u8::try_from(unit).is_ok_and(|unit| unit.to_ascii_lowercase() == byte)
        })
}

/// `units` appended to `buffer`'s first `length`: TooLong when they do not fit.
pub(crate) fn copy(units: &[u16], buffer: &mut [u16], length: &mut usize) -> Result<(), TooLong> {
    buffer
        .get_mut(*length..*length + units.len())
        .ok_or(TooLong)?
        .copy_from_slice(units);
    *length += units.len();
    Ok(())
}

/// UTF-16 text, shown as it decodes: an unpaired surrogate as U+FFFD.
pub struct Text<'a>(pub &'a [u16]);

impl fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for character in char::decode_utf16(self.0.iter().copied()) {
            fmt::Write::write_char(f, character.unwrap_or(char::REPLACEMENT_CHARACTER))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{narrow, wide};
    use crate::{parse, Command};

    #[test]
    fn a_line_loses_its_line_break_and_blanks() {
        assert_eq!(trim(&wide("  pwd \t\r\n")), wide("pwd"));
        assert_eq!(trim(&wide("pwd\r")), wide("pwd"));
        assert_eq!(trim(&wide("dir a b")), wide("dir a b"));
        assert_eq!(trim(&wide(" \r\n")), wide(""));
        assert_eq!(trim(&[]), wide(""));
    }

    #[test]
    fn a_line_feed_a_caret_escaped_is_text() {
        assert_eq!(narrow(without_break(&wide("set LF=^\n"))), "set LF=^\n");
        assert_eq!(narrow(without_break(&wide("set LF=^^\n"))), "set LF=^^");
        assert_eq!(narrow(without_break(&wide("echo x\r\n"))), "echo x");
        assert_eq!(parse(&wide("set LF=\n")), Command::Set(&wide("LF=\n")));
    }

    #[test]
    fn text_decodes_lossily() {
        assert_eq!(Text(&[u16::from(b'a'), 0xD800]).to_string(), "a\u{FFFD}");
    }
}
