//! A line's `%NAME%` variables and a batch file's `%0` to `%9` expanded, as cmd.exe expands them
//! before it reads the line: the dynamic variables, the edits (src/expand/edit.rs), the `%~`
//! modifiers (src/expand/modifiers.rs), and delayed expansion's `!NAME!` (src/expand/delayed.rs).

mod delayed;
mod edit;
mod modifiers;

use core::fmt;

pub use delayed::*;
pub use edit::*;
pub use modifiers::*;

use crate::{
    batch,
    copy,
    is_named,
    without_break,
    Clock,
    Date,
    Text,
    Time,
    EQUALS,
    MAX_LINE,
    PERCENT,
    QUOTE,
};

/// The line was too long: what does not fit a buffer.
#[derive(Debug, PartialEq, Eq)]
pub struct TooLong;

/// Why a line's variables could not be expanded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unexpanded {
    /// The expanded line does not fit.
    TooLong,
    /// In a batch file, a `%~` whose modifier letters no argument's digit follows (`%~q1`,
    /// `%~x`): where its `%` is in the line. Windows 2000's cmd reports it
    /// ([`PathOperator`]) and ends every batch file, as a line too long.
    PathOperator(usize),
}

impl From<TooLong> for Unexpanded {
    fn from(_: TooLong) -> Self {
        Unexpanded::TooLong
    }
}

/// What Windows 2000's cmd prints for a `%~` it cannot read ([`Unexpanded::PathOperator`]): the
/// line from that `%` on, then two empty lines (batedge's capture; the line's own break, then the
/// message's), then where to read about the forms.
pub struct PathOperator<'a>(pub &'a [u16]);

impl fmt::Display for PathOperator<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The following usage of the path operator in batch-parameter\r\n\
             substitution is invalid: {}\r\n\r\n\r\n\
             For valid formats type CALL /? or FOR /?\r\n",
            Text(self.0)
        )
    }
}

/// Where `%NAME%` finds its value: the process's environment, and what the dynamic variables
/// (`set /?`) show when no variable of their name exists.
pub trait Variables {
    /// The variable `name`'s value, written to the start of `value`: its length, None when there
    /// is no such variable, TooLong when it does not fit.
    fn get(&mut self, name: &[u16], value: &mut [u16]) -> Result<Option<usize>, TooLong>;

    /// The current directory (`%CD%`), written to the start of `value`: its length (0 when it
    /// cannot be read), TooLong when it does not fit.
    fn current_directory(&mut self, value: &mut [u16]) -> Result<usize, TooLong>;

    /// The local time (`%DATE%`, `%TIME%`).
    fn time(&mut self) -> Time;

    /// A random number from 0 to 32767 (`%RANDOM%`).
    fn random(&mut self) -> u16;

    /// The shell's own command line (`%CMDCMDLINE%`).
    fn command_line(&self) -> &[u16];

    /// `name`'s full path, as GetFullPathNameW makes it, written to the start of `value`: its
    /// length, None when it cannot be made or does not fit.
    fn full_path(&mut self, name: &[u16], value: &mut [u16]) -> Option<usize>;

    /// The file or directory at `path`: its attributes and size, None when there is none.
    fn file(&mut self, path: &[u16]) -> Option<(u32, u64)>;

    /// The full path `path` with each long name in it replaced by its 8.3 name, as
    /// GetShortPathNameW makes it, written to the start of `value`: its length, None when nothing
    /// goes by `path` or it does not fit.
    fn short_path(&mut self, path: &[u16], value: &mut [u16]) -> Option<usize>;

    /// When the file or directory at `path` was last written, in local time: None when there is
    /// none.
    fn written(&mut self, path: &[u16]) -> Option<Time>;
}

/// A batch file's arguments, as its lines' expansion reads them.
#[derive(Clone, Copy)]
pub struct Arguments<'a> {
    /// The batch's name as typed, then what followed it on its line (see [`batch::argument`]).
    pub line: &'a [u16],
    /// Which argument `%0` to `%9` each stand for, as `shift` left them: `%n` is the argument
    /// `shifted[n]`.
    pub shifted: [usize; 10],
    /// The batch file's path, as it was found: what `%~0`'s modifiers read when its name was not
    /// quoted.
    pub path: &'a [u16],
}

impl<'a> Arguments<'a> {
    /// A batch file's arguments before any `shift`.
    pub fn new(line: &'a [u16], path: &'a [u16]) -> Self {
        Arguments {
            line,
            shifted: core::array::from_fn(|n| n),
            path,
        }
    }

    /// `%n`, quotes kept: None past the last argument.
    pub fn get(&self, n: usize) -> Option<&'a [u16]> {
        batch::argument(self.line, self.shifted[n])
    }

    /// `shift /n`: `%n` to `%8` take the next one's argument, and `%9` the one after it.
    pub fn shift(&mut self, from: usize) {
        for n in from..9 {
            self.shifted[n] = self.shifted[n + 1];
        }
        self.shifted[9] += 1;
    }
}

/// The command extensions' version `%CMDEXTVERSION%` shows: Windows 2000's.
pub const EXTENSIONS_VERSION: u32 = 2;

/// UTF-16 units written into a slice, as `core::fmt::Write`: TooLong once they do not fit.
struct Units<'a> {
    buffer: &'a mut [u16],
    length: usize,
}

impl fmt::Write for Units<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for unit in text.encode_utf16() {
            *self.buffer.get_mut(self.length).ok_or(fmt::Error)? = unit;
            self.length += 1;
        }
        Ok(())
    }
}

/// `args` formatted into the start of `value`: the units written.
fn format(value: &mut [u16], args: fmt::Arguments<'_>) -> Result<usize, TooLong> {
    let mut units = Units {
        buffer: value,
        length: 0,
    };
    fmt::Write::write_fmt(&mut units, args).map_err(|_| TooLong)?;
    Ok(units.length)
}

/// The variable `name`'s value, at the start of `value`: the environment's, else a dynamic
/// variable's (`set /?`): `%CD%`, `%DATE%`, `%TIME%`, `%RANDOM%`, `%ERRORLEVEL%` (signed),
/// `%CMDEXTVERSION%`, `%CMDCMDLINE%`. None for neither.
fn variable(
    name: &[u16],
    errorlevel: u32,
    variables: &mut dyn Variables,
    value: &mut [u16],
) -> Result<Option<usize>, TooLong> {
    if name.is_empty() {
        return Ok(None);
    }
    // A line's worth, its terminator's room included: a longer value is nothing.
    let room = value.len().min(VALUE);
    match variables.get(name, &mut value[..room]) {
        Ok(Some(length)) => return Ok(Some(length)),
        Ok(None) => {}
        Err(TooLong) if room == VALUE || longer_than_a_line(name, variables) => {
            return Ok(Some(0));
        }
        Err(TooLong) => return Err(TooLong),
    }
    let length = if is_named(name, "errorlevel") {
        format(value, format_args!("{}", errorlevel as i32))?
    } else if is_named(name, "cd") {
        variables.current_directory(value)?
    } else if is_named(name, "date") {
        let time = variables.time();
        format(value, format_args!("{}", Date(&time)))?
    } else if is_named(name, "time") {
        let time = variables.time();
        format(value, format_args!("{}", Clock(&time)))?
    } else if is_named(name, "random") {
        let random = variables.random();
        format(value, format_args!("{random}"))?
    } else if is_named(name, "cmdextversion") {
        format(value, format_args!("{EXTENSIONS_VERSION}"))?
    } else if is_named(name, "cmdcmdline") {
        let line = variables.command_line();
        value
            .get_mut(..line.len())
            .ok_or(TooLong)?
            .copy_from_slice(line);
        line.len()
    } else {
        return Ok(None);
    };
    Ok(Some(length))
}

/// Whether the environment's variable `name` holds more than a line ([`MAX_LINE`] units): its
/// value then expands to nothing, as Windows 2000's cmd, which reads a value into a line's
/// buffer, expands it (batlong's capture: a value of 3,001 characters, set by a `for`, gives an
/// empty `%NAME:~-6%`), where a shorter one that does not fit the line makes it too long.
#[inline(never)]
fn longer_than_a_line(name: &[u16], variables: &mut dyn Variables) -> bool {
    let mut probe = [0; VALUE];
    variables.get(name, &mut probe).is_err()
}

/// The units a variable's value is read into: a line ([`MAX_LINE`]) and its terminator.
const VALUE: usize = MAX_LINE + 1;

/// `line` with its variables expanded, in `expanded`, [`MAX_LINE`] units at most, its line break
/// aside: `%NAME%` becomes NAME's value (see [`variable`]; names compare whatever the case of
/// their letters), `%NAME:~n,m%` the part of its value [`substring`] and [`cut`] say, and
/// `%NAME:old=new%` its value with `old` replaced (`replace`, src/expand/edit.rs).
///
/// Interactively (`batch` None), an undefined `%NAME%` keeps its `%` and name, its closing `%`
/// free to open the next variable, and a `%` without a closing one stays.
///
/// In a batch file (`batch` its arguments), `%0` to `%9` are its arguments (nothing past the
/// last), `%*` all of them after its name, `%~1` an argument without its quotes, and `%~f1` with
/// [`MODIFIERS`] the parts of its path ([`modified`]); `%%` is `%`; an undefined `%NAME%` is
/// nothing, an undefined `%NAME:...` loses `%NAME:` and the scan goes on after the colon, and a
/// `%` without a closing one goes.
///
/// In a batch file, a `%~` whose modifier letters no digit follows cannot be read
/// ([`Unexpanded::PathOperator`]); `%~$` is read as a variable's `%`.
///
/// TooLong when the expanded line does not fit `expanded`.
pub fn expand<'a>(
    line: &[u16],
    errorlevel: u32,
    batch: Option<&Arguments<'_>>,
    variables: &mut dyn Variables,
    expanded: &'a mut [u16],
) -> Result<&'a [u16], Unexpanded> {
    expand_within(line, MAX_LINE, errorlevel, batch, variables, expanded)
}

/// [`expand`], the expanded line `limit` units at most (its line break aside): [`MAX_LINE`] for a
/// batch file's line, [`MAX_COMMAND`](crate::MAX_COMMAND) for a typed one or `/C`'s string.
pub fn expand_within<'a>(
    line: &[u16],
    limit: usize,
    errorlevel: u32,
    batch: Option<&Arguments<'_>>,
    variables: &mut dyn Variables,
    expanded: &'a mut [u16],
) -> Result<&'a [u16], Unexpanded> {
    let mut length = 0;
    let mut at = 0;
    while at < line.len() {
        if line[at] != PERCENT {
            copy(&line[at..at + 1], expanded, &mut length)?;
            at += 1;
            continue;
        }
        if let Some(arguments) = batch {
            let next = line.get(at + 1).copied();
            let digit = |unit: Option<u16>| {
                unit.and_then(|unit| char::from_u32(u32::from(unit)))
                    .and_then(|c| c.to_digit(10))
                    .map(|digit| digit as usize)
            };
            if next.is_none() {
                break;
            }
            if next == Some(PERCENT) {
                copy(&[PERCENT], expanded, &mut length)?;
                at += 2;
                continue;
            }
            if let Some(n) = digit(next) {
                copy(arguments.get(n).unwrap_or(&[]), expanded, &mut length)?;
                at += 2;
                continue;
            }
            if next == Some(u16::from(b'*')) {
                copy(batch::all(arguments.line), expanded, &mut length)?;
                at += 2;
                continue;
            }
            if next == Some(u16::from(b'~')) {
                let letters = &line[at + 2..];
                let letters = &letters[..letters
                    .iter()
                    .take_while(|&&unit| {
                        u8::try_from(unit).is_ok_and(|byte| MODIFIERS.contains(&byte))
                    })
                    .count()];
                let end = at + 2 + letters.len();
                if let Some(n) = digit(line.get(end).copied()) {
                    let argument = batch::unquote(arguments.get(n).unwrap_or(&[]));
                    if letters.is_empty() {
                        copy(argument, expanded, &mut length)?;
                    } else {
                        // `%0` unquoted is the batch file found, its extension included.
                        let quoted = arguments
                            .get(n)
                            .is_some_and(|text| text.first() == Some(&QUOTE));
                        let name = if n == 0 && !quoted && arguments.shifted[0] == 0 {
                            arguments.path
                        } else {
                            argument
                        };
                        length += modified(name, letters, variables, &mut expanded[length..])?;
                    }
                    at = end + 1;
                    continue;
                }
                // `%~$NAME:1` is no form this shell reads (see the README); `%~` ending the line
                // stays as it is.
                if line.get(end).is_some_and(|&unit| unit != u16::from(b'$')) {
                    return Err(Unexpanded::PathOperator(at));
                }
            }
        }
        let Some(close) = line[at + 1..].iter().position(|&unit| unit == PERCENT) else {
            if batch.is_none() {
                copy(&[PERCENT], expanded, &mut length)?;
            }
            at += 1;
            continue;
        };
        let close = at + 1 + close;
        let name = &line[at + 1..close];
        if let Some(colon) = name.iter().position(|&unit| unit == u16::from(b':')) {
            let (base, spec) = (&name[..colon], &name[colon + 1..]);
            let edited = spec.first() == Some(&u16::from(b'~')) || spec.contains(&EQUALS);
            if edited {
                match variable(base, errorlevel, variables, &mut expanded[length..])? {
                    Some(value) => {
                        length += edit(name, colon, value, &mut expanded[length..])?;
                        at = close + 1;
                        continue;
                    }
                    None if batch.is_some() => {
                        // `%NAME:` goes; what follows the colon is read on.
                        at += 1 + colon + 1;
                        continue;
                    }
                    None => {}
                }
            }
        }
        match variable(name, errorlevel, variables, &mut expanded[length..])? {
            Some(value) => {
                length += value;
                at = close + 1;
            }
            None if batch.is_some() => at = close + 1,
            None => {
                copy(&line[at..close], expanded, &mut length)?;
                at = close;
            }
        }
    }
    if without_break(&expanded[..length]).len() > limit {
        return Err(Unexpanded::TooLong);
    }
    Ok(&expanded[..length])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{expanded, in_batch, in_shifted_batch, narrow, wide, Fake};
    use crate::LINE;

    #[test]
    fn a_batch_s_arguments() {
        let mut fake = Fake::new(&[]);
        let arguments = "t.cmd a \"b c\" d";
        assert_eq!(
            in_batch("%0|%1|%2|%3|%4|", arguments, &mut fake),
            "t.cmd|a|\"b c\"|d||"
        );
        assert_eq!(in_batch("[%*]", arguments, &mut fake), "[a \"b c\" d]");
        assert_eq!(in_batch("[%*]", "t", &mut fake), "[]");
        assert_eq!(in_batch("%~2 %~1", arguments, &mut fake), "b c a");
    }

    #[test]
    fn shift_moves_the_arguments_down() {
        let mut fake = Fake::new(&[]);
        let line = wide("t a b c d e f g h i j k");
        let path = wide("C:\\D\\t.cmd");
        let mut arguments = Arguments::new(&line, &path);
        arguments.shift(0);
        assert_eq!(
            in_shifted_batch("[%0][%1][%9][%*]", arguments, &mut fake),
            "[a][b][j][a b c d e f g h i j k]"
        );
        let mut arguments = Arguments::new(&line, &path);
        arguments.shift(2);
        assert_eq!(
            in_shifted_batch("[%0][%1][%2][%9]", arguments, &mut fake),
            "[t][a][c][j]"
        );
        // Shifted, %0's modifiers read the argument it now is.
        let mut arguments = Arguments::new(&line, &path);
        arguments.shift(0);
        assert_eq!(
            in_shifted_batch("[%~f0]", arguments, &mut fake),
            "[C:\\WINNT\\a]"
        );
    }

    #[test]
    fn percent_star_keeps_the_separators_after_the_name_s_blanks() {
        let mut fake = Fake::new(&[]);
        assert_eq!(in_batch("[%*]", "t.cmd ,;x y", &mut fake), "[,;x y]");
        assert_eq!(in_batch("[%1][%2]", "t.cmd ,;x y", &mut fake), "[x][y]");
    }

    #[test]
    fn in_a_batch_undefined_is_nothing_and_percent_percent_is_one() {
        let mut fake = Fake::new(&[("A", "1")]);
        assert_eq!(in_batch("[%NOPE%][%A%]", "t", &mut fake), "[][1]");
        assert_eq!(in_batch("50%% done", "t", &mut fake), "50% done");
        assert_eq!(in_batch("50%", "t", &mut fake), "50");
        assert_eq!(in_batch("50% off", "t", &mut fake), "50 off");
        assert_eq!(in_batch("%errorlevel%", "t", &mut fake), "7");
        assert_eq!(in_batch("%~", "t", &mut fake), "~");
    }

    #[test]
    fn a_modifier_no_digit_follows_cannot_be_read() {
        // batedge: an unknown letter, one after a known one, a known one and no digit.
        let mut fake = Fake::new(&[]);
        let arguments = wide("one");
        let path = wide("C:\\D\\t.cmd");
        let arguments = Arguments::new(&arguments, &path);
        let mut buffer = [0; 64];
        let mut at = |line: &str| {
            expand(&wide(line), 0, Some(&arguments), &mut fake, &mut buffer).map(narrow)
        };
        assert_eq!(at("echo [%~1] [%~q1]"), Err(Unexpanded::PathOperator(12)));
        assert_eq!(at("echo [%~n1] [%~nq1]"), Err(Unexpanded::PathOperator(13)));
        assert_eq!(at("echo [%~x]"), Err(Unexpanded::PathOperator(6)));
        // `%%~` is a for's, after its `%%` is read.
        assert_eq!(
            at("for %%f in (x) do %%~nf"),
            Ok("for %f in (x) do %~nf".into())
        );
        let shown = PathOperator(&wide("%~q1]")).to_string();
        assert_eq!(
            shown,
            "The following usage of the path operator in batch-parameter\r\n\
             substitution is invalid: %~q1]\r\n\r\n\r\nFor valid formats type CALL /? or FOR /?\r\n"
        );
    }

    #[test]
    fn the_other_dynamic_variables() {
        let mut fake = Fake::new(&[]);
        assert_eq!(
            expanded(
                "%date%|%TIME%|%random%|%CmdExtVersion%|%cmdcmdline%",
                0,
                &mut fake
            ),
            Ok("Tue 11/03/2026|18:31:59.12|12345|2|cmd".to_string())
        );
        let mut fake = Fake::new(&[("DATE", "d"), ("RANDOM", "r")]);
        assert_eq!(
            expanded("%date%%random%", 0, &mut fake),
            Ok("dr".to_string())
        );
    }

    #[test]
    fn a_variable_expands_whatever_its_case() {
        let mut fake = Fake::new(&[("F2KX", "hello")]);
        assert_eq!(
            expanded("echo %F2KX% %f2kx%!\r\n", 0, &mut fake),
            Ok("echo hello hello!\r\n".to_string())
        );
    }

    #[test]
    fn an_undefined_variable_and_a_lone_percent_stay() {
        let mut fake = Fake::new(&[("A", "1")]);
        assert_eq!(
            expanded("echo %NOPE% 50%", 0, &mut fake),
            Ok("echo %NOPE% 50%".to_string())
        );
        assert_eq!(expanded("%%", 0, &mut fake), Ok("%%".to_string()));
        // The undefined name's closing % opens the next variable.
        assert_eq!(expanded("%x%A%", 0, &mut fake), Ok("%x1".to_string()));
        assert_eq!(expanded("%A%%A%", 0, &mut fake), Ok("11".to_string()));
    }

    #[test]
    fn errorlevel_and_cd_are_dynamic() {
        let mut fake = Fake::new(&[]);
        assert_eq!(
            expanded("%ERRORLEVEL% %cd%", 9009, &mut fake),
            Ok("9009 C:\\WINNT".to_string())
        );
        assert_eq!(
            expanded("%errorlevel%", 0xC000_013A, &mut fake),
            Ok("-1073741510".to_string())
        );
        let mut fake = Fake::new(&[("ERRORLEVEL", "x"), ("CD", "y")]);
        assert_eq!(
            expanded("%ERRORLEVEL%%CD%", 1, &mut fake),
            Ok("xy".to_string())
        );
    }

    #[test]
    fn an_expansion_past_the_longest_line_is_too_long() {
        let mut fake = Fake::new(&[]);
        let mut buffer = [0; LINE];
        let line = wide(&"x".repeat(MAX_LINE));
        assert!(expand(&line, 0, None, &mut fake, &mut buffer).is_ok());
        let mut with_break = line.clone();
        with_break.extend(wide("\r\n"));
        assert!(expand(&with_break, 0, None, &mut fake, &mut buffer).is_ok());
        let longer = wide(&"x".repeat(MAX_LINE + 1));
        assert_eq!(
            expand(&longer, 0, None, &mut fake, &mut buffer),
            Err(Unexpanded::TooLong)
        );
    }

    #[test]
    fn an_expansion_past_the_buffer_is_too_long() {
        let long = "v".repeat(60);
        let mut fake = Fake::new(&[("A", &long)]);
        assert_eq!(expanded("12345%A%", 0, &mut fake), Err(Unexpanded::TooLong));
        assert_eq!(
            expanded(&"x".repeat(65), 0, &mut fake),
            Err(Unexpanded::TooLong)
        );
        assert_eq!(expanded("%errorlevel%", 1, &mut fake).unwrap(), "1");
    }

    #[test]
    fn a_value_longer_than_a_line_expands_to_nothing() {
        // batlong: a value of 3,001 characters, its substrings empty, the variable defined.
        let long = "0".repeat(3000) + "7";
        let mut fake = Fake::new(&[("R", &long), ("S", &"1".repeat(MAX_LINE))]);
        let mut buffer = [0; LINE];
        let arguments = Arguments::new(&[], &[]);
        let line = wide("[%R:~-6%], [%R:~2995%] [%R%]");
        assert_eq!(
            expand(&line, 0, Some(&arguments), &mut fake, &mut buffer).map(narrow),
            Ok("[], [] []".to_string())
        );
        // A line's worth is read, and makes the line too long when the line cannot hold it.
        let line = wide("x%S%");
        assert_eq!(
            expand(&line, 0, None, &mut fake, &mut buffer),
            Err(Unexpanded::TooLong)
        );
        assert_eq!(
            expand(&wide("%S%"), 0, None, &mut fake, &mut buffer).map(|text| text.len()),
            Ok(MAX_LINE)
        );
    }
}
