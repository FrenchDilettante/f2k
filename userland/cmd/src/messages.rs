//! What the shell prints for a Win32 error or a command it cannot run, and the fixed lines of
//! `echo`, `set` and `type`: Windows 2000's cmd's texts.

use core::fmt;

use crate::{Text, FILE_NOT_FOUND, PATH_NOT_FOUND};

/// Windows 2000's text for a Win32 error a built-in reports, CR LF included: None for one the
/// shell has no text for.
pub fn message(error: u32) -> Option<&'static str> {
    match error {
        2 => Some(FILE_NOT_FOUND),
        3 => Some(PATH_NOT_FOUND),
        5 => Some("Access is denied.\r\n"),
        32 => Some(
            "The process cannot access the file because it is being used by another process.\r\n",
        ),
        123 => Some("The filename, directory name, or volume label syntax is incorrect.\r\n"),
        _ => None,
    }
}

/// What `echo` alone prints: echo's state.
pub struct EchoState(pub bool);

impl fmt::Display for EchoState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ECHO is {}.\r\n", if self.0 { "on" } else { "off" })
    }
}

/// What `set P` prints when no variable's name starts with P.
pub struct NotDefined<'a>(pub &'a [u16]);

impl fmt::Display for NotDefined<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Environment variable {} not defined\r\n", Text(self.0))
    }
}

/// What `type` prints before each file when it is given several: an empty line, the name as
/// given, then two empty lines.
pub struct TypeHeader<'a>(pub &'a [u16]);

impl fmt::Display for TypeHeader<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\r\n{}\r\n\r\n\r\n", Text(self.0))
    }
}

/// What `type` prints after a file of several it could not read.
pub struct NotProcessed<'a>(pub &'a [u16]);

impl fmt::Display for NotProcessed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Error occurred while processing: {}.\r\n", Text(self.0))
    }
}

/// What Windows 2000's cmd prints when no program goes by a command's word.
pub struct NotRecognized<'a>(pub &'a [u16]);

impl fmt::Display for NotRecognized<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "'{}' is not recognized as an internal or external command,\r\n\
             operable program or batch file.\r\n",
            Text(self.0)
        )
    }
}

/// What the shell prints when a program it found cannot be started (an image that is not a
/// Windows program, for one): the word and the Win32 error.
pub struct CannotRun<'a>(pub &'a [u16], pub u32);

impl fmt::Display for CannotRun<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "'{}' cannot be run (error {}).\r\n",
            Text(self.0),
            self.1
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::wide;

    #[test]
    fn type_s_header_and_error() {
        assert_eq!(
            TypeHeader(&wide("a.txt")).to_string(),
            "\r\na.txt\r\n\r\n\r\n"
        );
        assert_eq!(
            NotProcessed(&wide("b")).to_string(),
            "Error occurred while processing: b.\r\n"
        );
        assert_eq!(message(2), Some(FILE_NOT_FOUND));
        assert_eq!(message(1), None);
    }

    #[test]
    fn an_unknown_command_says_so_as_windows_does() {
        assert_eq!(
            NotRecognized(&wide("foo")).to_string(),
            "'foo' is not recognized as an internal or external command,\r\n\
             operable program or batch file.\r\n"
        );
    }

    #[test]
    fn a_program_that_cannot_run_shows_its_error() {
        assert_eq!(
            CannotRun(&wide("x"), 193).to_string(),
            "'x' cannot be run (error 193).\r\n"
        );
    }
}
