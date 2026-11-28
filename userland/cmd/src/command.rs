//! A line read as a command: a built-in and its argument, or the program its first word names (and
//! the command line it is started with); `set`'s, `path`'s and `type`'s arguments read.

use crate::{
    builtins,
    ends_echo,
    ends_program,
    ends_word,
    fold,
    is_blank,
    is_delimiter,
    is_named,
    same_name,
    skip_blanks,
    trim_blanks,
    trim_end,
    AT,
    EQUALS,
    LF,
    QUOTE,
    SPACE,
};

/// A line, read: what the shell does with it.
#[derive(Debug, PartialEq, Eq)]
pub enum Command<'a> {
    /// Nothing but blanks (and `@`): prompt again.
    Empty,
    /// `call`: the command its argument holds, expanded a second time; a batch file it names
    /// returns to the caller.
    Call(&'a [u16]),
    /// `exit`, its argument (see [`batch::exit`](crate::batch::exit)): the shell ends, or with `/B`
    /// the batch.
    Exit(&'a [u16]),
    /// `goto`, its argument (see [`flow::label::goto`](crate::flow::label::goto)): the batch file
    /// goes on at a label.
    Goto(&'a [u16]),
    /// `rem`: a remark, nothing done.
    Remark,
    /// `setlocal`, its argument (see [`locals`](crate::locals)): the environment saved, in a batch
    /// file.
    Setlocal(&'a [u16]),
    /// `endlocal`: the environment the last `setlocal` saved put back, in a batch file.
    Endlocal,
    /// `cd` or `chdir`: without an argument, print the current directory; with one, change to it
    /// (the quotes around it dropped).
    ChangeDirectory(Option<&'a [u16]>),
    /// `cls`: the screen cleared (its arguments ignored, but for a switch: see
    /// [`Command::Incorrect`]).
    ClearScreen,
    /// `shift`: a batch file's arguments from `%n` on move down one (`%n` takes `%n+1`'s value);
    /// `%*` stays.
    Shift(usize),
    /// A built-in whose arguments it refuses (`cd/`, `cls /x`, `shift /x`): `The syntax of the
    /// command is incorrect.`, and it fails.
    Incorrect,
    /// `echo`, in one of its forms.
    Echo(Echo<'a>),
    /// `path`: without an argument, show PATH; with one, set it (`;` alone clears it).
    Path(Option<&'a [u16]>),
    /// `prompt`: without an argument, back to the default prompt; with one, the new prompt.
    Prompt(Option<&'a [u16]>),
    /// `set`, its argument (see [`Set`]): leading blanks skipped, trailing ones kept.
    Set(&'a [u16]),
    /// `type`: the files its argument names (see [`Names`]).
    Type(&'a [u16]),
    /// `ver`: the version (its arguments ignored).
    Version,
    /// A file, console or clock built-in (see [`builtins`]).
    Builtin(builtins::Builtin<'a>),
    /// Anything else: the program the line's first word names (see [`program_name`]), run with
    /// the line (blanks trimmed) as its command line.
    Run { line: &'a [u16], word: &'a [u16] },
}

/// What `echo` does.
#[derive(Debug, PartialEq, Eq)]
pub enum Echo<'a> {
    /// `echo` alone (or followed by blanks only): echo's state shown.
    Show,
    /// `echo on`.
    On,
    /// `echo off`.
    Off,
    /// `echo text`, `echo.`: the text printed as given, then CR LF.
    Text(&'a [u16]),
}

/// What `set`'s argument asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Set<'a> {
    /// `set` alone: every variable; `set P`: the variables whose names start with P.
    Show(Option<&'a [u16]>),
    /// `set NAME=value`: NAME set to value, or deleted when value is empty.
    Assign { name: &'a [u16], value: &'a [u16] },
    /// `set =value`: no name.
    Incorrect,
}

/// `line` without its leading blanks and `@`s (a batch file's line hides its echo with one), and
/// without the CR LF a typed line ends with. A line feed alone is the command's text: one that
/// escaped it once (`set LF=^` before two empty lines sets a line feed).
pub(crate) fn command_start(line: &[u16]) -> &[u16] {
    let cr = u16::from(b'\r');
    let mut line = line
        .strip_suffix(&[cr, LF])
        .or_else(|| line.strip_suffix(&[cr]))
        .unwrap_or(line);
    loop {
        line = skip_blanks(line);
        match line.split_first() {
            Some((&AT, rest)) => line = rest,
            _ => break,
        }
    }
    line
}

/// A line's command word as a built-in's is read ([`ends_word`]), and the rest of the line.
pub(crate) fn command_word(line: &[u16]) -> (&[u16], &[u16]) {
    let end = line
        .iter()
        .position(|&unit| ends_word(unit))
        .unwrap_or(line.len());
    line.split_at(end)
}

/// Whether some word of `argument`, outside quotes, starts with a switch's `/`: words are
/// separated by blanks and by `,` `;` `=`.
fn has_switch(argument: &[u16]) -> bool {
    let mut quoted = false;
    let mut start = true;
    for &unit in argument {
        if unit == QUOTE {
            quoted = !quoted;
        }
        if !quoted && start && unit == u16::from(b'/') {
            return true;
        }
        start = !quoted && is_delimiter(unit);
    }
    false
}

/// What a line read says to do, once expanded. Leading `@`s go (a batch file's line hides its
/// echo with one). The command word is the line's first: a built-in's ends at a delimiter or one
/// of the characters [`ends_word`] lists (`echo`'s at one of the characters it runs into), and
/// built-ins are recognized whatever their case; a program's word ends at a delimiter or a `/`
/// after its first character, outside quotes.
pub fn parse(line: &[u16]) -> Command<'_> {
    let line = command_start(line);
    if trim_end(line).is_empty() {
        return Command::Empty;
    }
    if line.len() >= 4 && is_named(&line[..4], "echo") {
        match line.get(4) {
            None => return Command::Echo(Echo::Show),
            Some(&unit) if ends_echo(unit) => return Command::Echo(echo(unit, &line[5..])),
            Some(_) => {}
        }
    }
    let (word, rest) = command_word(line);
    let argument = skip_blanks(rest);
    if is_named(word, "exit") {
        return Command::Exit(trim_blanks(argument));
    }
    if is_named(word, "rem") {
        return Command::Remark;
    }
    if is_named(word, "setlocal") {
        return Command::Setlocal(trim_blanks(argument));
    }
    if is_named(word, "endlocal") {
        return Command::Endlocal;
    }
    if is_named(word, "call") {
        return Command::Call(argument);
    }
    if is_named(word, "goto") {
        return Command::Goto(argument);
    }
    if is_named(word, "shift") {
        return shift(trim_blanks(argument));
    }
    if is_named(word, "cd") || is_named(word, "chdir") {
        return change_directory(trim_blanks(argument));
    }
    if is_named(word, "cls") {
        // A switch it does not take (any, as `cls /x`) is refused; other words are ignored.
        if has_switch(argument) {
            return Command::Incorrect;
        }
        return Command::ClearScreen;
    }
    if is_named(word, "ver") {
        return Command::Version;
    }
    if is_named(word, "set") {
        return Command::Set(argument);
    }
    if is_named(word, "type") {
        return Command::Type(argument);
    }
    if is_named(word, "path") {
        let argument = trim_blanks(after_equals(argument));
        return Command::Path((!argument.is_empty()).then_some(argument));
    }
    if is_named(word, "prompt") {
        let argument = after_equals(argument);
        return Command::Prompt((!trim_end(argument).is_empty()).then_some(argument));
    }
    if let Some(builtin) = builtins::parse(word, argument) {
        return Command::Builtin(builtin);
    }
    let line = trim_end(line);
    let mut quoted = false;
    let word = &line[..line
        .iter()
        .enumerate()
        .position(|(at, &unit)| {
            if unit == QUOTE {
                quoted = !quoted;
            }
            !quoted && (is_blank(unit) || (at > 0 && ends_program(unit)))
        })
        .unwrap_or(line.len())];
    Command::Run { line, word }
}

/// `cd`'s argument read: none, a path (its quotes removed), or, after `/D` (which changes the
/// drive too, as changing the directory does here), a path; any other switch is refused (`cd/`).
fn change_directory(argument: &[u16]) -> Command<'_> {
    let mut argument = argument;
    if argument.first() == Some(&u16::from(b'/')) {
        let drive = argument.len() >= 2
            && fold(argument[1]) == u16::from(b'D')
            && argument.get(2).is_none_or(|&unit| is_blank(unit));
        if !drive {
            return Command::Incorrect;
        }
        argument = skip_blanks(&argument[2..]);
    }
    let argument = unquote(argument);
    Command::ChangeDirectory((!argument.is_empty()).then_some(argument))
}

/// `shift`'s argument read: none (or words, ignored) shifts from `%0`, `/n` (a digit from 0 to 8)
/// from `%n`; any other switch is refused.
fn shift(argument: &[u16]) -> Command<'_> {
    match argument {
        [slash, digit] if *slash == u16::from(b'/') => {
            match char::from_u32(u32::from(*digit)).and_then(|c| c.to_digit(10)) {
                Some(digit @ 0..=8) => Command::Shift(digit as usize),
                _ => Command::Incorrect,
            }
        }
        [slash, ..] if *slash == u16::from(b'/') => Command::Incorrect,
        _ => Command::Shift(0),
    }
}

/// The name a program's word gives, in `out`: the word without its quotes (`"C:\a b\x"` names
/// `C:\a b\x`). None when it does not fit.
pub fn program_name<'a>(word: &[u16], out: &'a mut [u16]) -> Option<&'a [u16]> {
    let mut length = 0;
    for &unit in word.iter().filter(|&&unit| unit != QUOTE) {
        *out.get_mut(length)? = unit;
        length += 1;
    }
    Some(&out[..length])
}

/// `text` without the quotes around it: a leading quote and the last one after it go, the text
/// after that last quote too (`cd "C:\Program Files"`, as `cd /?` writes it).
fn unquote(text: &[u16]) -> &[u16] {
    match text.split_first() {
        Some((&QUOTE, rest)) => match rest.iter().rposition(|&unit| unit == QUOTE) {
            Some(last) => &rest[..last],
            None => rest,
        },
        _ => text,
    }
}

/// `argument` without an `=` it starts with and the blanks after that (`path=x`, `prompt=$g`).
fn after_equals(argument: &[u16]) -> &[u16] {
    match argument.split_first() {
        Some((&EQUALS, rest)) => skip_blanks(rest),
        _ => argument,
    }
}

/// `echo`'s form: `separator` is the unit after the word, `text` what follows it.
fn echo(separator: u16, text: &[u16]) -> Echo<'_> {
    if !is_blank(separator) {
        return Echo::Text(text);
    }
    let word = trim_blanks(text);
    if word.is_empty() {
        Echo::Show
    } else if is_named(word, "on") {
        Echo::On
    } else if is_named(word, "off") {
        Echo::Off
    } else {
        Echo::Text(text)
    }
}

/// What `set`'s argument asks for. `set "NAME=value"` (command extensions) assigns what is
/// between the first quote and the last; a name is everything before the first `=`, blanks
/// included, and a value everything after it.
pub fn set(argument: &[u16]) -> Set<'_> {
    let mut argument = argument;
    if let Some((&QUOTE, rest)) = argument.split_first() {
        argument = match rest.iter().rposition(|&unit| unit == QUOTE) {
            Some(last) => &rest[..last],
            None => rest,
        };
    }
    match argument.iter().position(|&unit| unit == EQUALS) {
        Some(0) => Set::Incorrect,
        Some(equals) => Set::Assign {
            name: &argument[..equals],
            value: &argument[equals + 1..],
        },
        None => {
            if trim_end(argument).is_empty() {
                return Set::Show(None);
            }
            // A `/?` after the prefix goes, and what follows it; then the prefix loses one
            // trailing blank and keeps the others (`set X   ` lists no `X`, but `set X > nul`
            // lists it), as Windows 2000's set reads it.
            let help = argument.windows(3).position(|units| {
                is_blank(units[0]) && units[1] == u16::from(b'/') && units[2] == u16::from(b'?')
            });
            let prefix = match help {
                Some(blank) => &argument[..=blank],
                None => argument,
            };
            Set::Show(Some(match prefix.split_last() {
                Some((&last, rest)) if is_blank(last) => rest,
                _ => prefix,
            }))
        }
    }
}

/// Whether `set` lists the environment block's `entry` (`NAME=value`): never a drive's current
/// directory (`=C:=C:\`, a name starting with `=`), and, with a prefix, only a name starting with
/// it, whatever the case of its ASCII letters.
pub fn listed(entry: &[u16], prefix: Option<&[u16]>) -> bool {
    if entry.first() == Some(&EQUALS) {
        return false;
    }
    let name = &entry[..entry
        .iter()
        .position(|&unit| unit == EQUALS)
        .unwrap_or(entry.len())];
    prefix
        .is_none_or(|prefix| name.len() >= prefix.len() && same_name(&name[..prefix.len()], prefix))
}

/// The value of the environment block's `entry` (`NAME=value`) when its name is `name`, whatever
/// the case of its ASCII letters.
pub fn value_of<'a>(entry: &'a [u16], name: &[u16]) -> Option<&'a [u16]> {
    match entry.get(name.len()) {
        Some(&EQUALS) if same_name(&entry[..name.len()], name) => Some(&entry[name.len() + 1..]),
        _ => None,
    }
}

/// Whether `path`'s argument clears PATH: `;` alone.
pub fn clears_path(argument: &[u16]) -> bool {
    argument == [u16::from(b';')]
}

/// The file names `type`'s argument holds: separated by blanks, a name in double quotes kept
/// whole, its quotes dropped.
pub struct Names<'a>(pub &'a [u16]);

impl<'a> Iterator for Names<'a> {
    type Item = &'a [u16];

    fn next(&mut self) -> Option<&'a [u16]> {
        let rest = skip_blanks(self.0);
        if rest.is_empty() {
            self.0 = rest;
            return None;
        }
        let (name, after) = if rest[0] == QUOTE {
            let inner = &rest[1..];
            match inner.iter().position(|&unit| unit == QUOTE) {
                Some(close) => (&inner[..close], &inner[close + 1..]),
                None => (inner, &inner[inner.len()..]),
            }
        } else {
            let end = rest
                .iter()
                .position(|&unit| is_blank(unit))
                .unwrap_or(rest.len());
            rest.split_at(end)
        };
        self.0 = after;
        Some(name)
    }
}

/// `line`, which starts with the program's `word`, copied into `buffer` then a NUL, the command
/// line CreateProcessW takes: a blank goes between the word and what follows it when the word
/// ended at another delimiter (`x,a` runs `x` with `x ,a`), as Windows 2000's cmd hands it on.
/// None when it does not fit.
pub fn command_line<'a>(
    line: &[u16],
    word: &[u16],
    buffer: &'a mut [u16],
) -> Option<&'a mut [u16]> {
    let (word, rest) = line.split_at(word.len().min(line.len()));
    let blank = rest.first().is_some_and(|&unit| !is_blank(unit));
    let length = line.len() + usize::from(blank);
    let command = buffer.get_mut(..length + 1)?;
    command[..word.len()].copy_from_slice(word);
    if blank {
        command[word.len()] = SPACE;
    }
    command[length - rest.len()..length].copy_from_slice(rest);
    command[length] = 0;
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{narrow, wide};
    use crate::{EchoState, NotDefined};

    #[test]
    fn an_empty_line_prompts_again() {
        assert_eq!(parse(&wide("\r\n")), Command::Empty);
        assert_eq!(parse(&wide("\t  \r\n")), Command::Empty);
        assert_eq!(parse(&wide(" @ \r\n")), Command::Empty);
    }

    #[test]
    fn exit_whatever_its_case() {
        assert_eq!(parse(&wide("exit\r\n")), Command::Exit(&[]));
        assert_eq!(parse(&wide("  EXIT\r\n")), Command::Exit(&[]));
        let argument = wide("/b 3");
        assert_eq!(parse(&wide("Exit  /b 3 \r\n")), Command::Exit(&argument));
    }

    #[test]
    fn rem_and_call() {
        assert_eq!(parse(&wide("rem a %x% b\r\n")), Command::Remark);
        assert_eq!(parse(&wide("@REM\r\n")), Command::Remark);
        let argument = wide("t.cmd a ");
        assert_eq!(parse(&wide("call  t.cmd a \r\n")), Command::Call(&argument));
        assert_eq!(parse(&wide("call\r\n")), Command::Call(&[]));
    }

    #[test]
    fn a_quoted_program_word_runs_to_its_closing_quote() {
        let line = wide("\"C:\\a b\\x.exe\" y");
        assert_eq!(
            parse(&line),
            Command::Run {
                line: &line,
                word: &wide("\"C:\\a b\\x.exe\"")
            }
        );
        let mut out = [0; 16];
        assert_eq!(
            program_name(&wide("\"C:\\a b\\x\""), &mut out),
            Some(&wide("C:\\a b\\x")[..])
        );
        assert_eq!(program_name(&wide("x"), &mut [0; 0]), None);
    }

    #[test]
    fn cd_and_chdir_with_and_without_a_path() {
        assert_eq!(parse(&wide("cd\r\n")), Command::ChangeDirectory(None));
        assert_eq!(parse(&wide("CHDIR   \r\n")), Command::ChangeDirectory(None));
        let path = wide("C:\\Program Files");
        assert_eq!(
            parse(&wide("Cd   C:\\Program Files  \r\n")),
            Command::ChangeDirectory(Some(&path))
        );
        assert_eq!(
            parse(&wide("chdir\t\\\r\n")),
            Command::ChangeDirectory(Some(&wide("\\")))
        );
        // The quotes around the path go.
        assert_eq!(
            parse(&wide("cd \"C:\\Program Files\" \r\n")),
            Command::ChangeDirectory(Some(&path))
        );
        assert_eq!(
            parse(&wide("cd \"C:\\Program Files")),
            Command::ChangeDirectory(Some(&path))
        );
        assert_eq!(parse(&wide("cd \"\"")), Command::ChangeDirectory(None));
    }

    #[test]
    fn a_built_in_word_ends_at_a_blank_or_a_delimiter() {
        let line = wide("cdrom");
        assert_eq!(
            parse(&wide("cdrom\r\n")),
            Command::Run {
                line: &line,
                word: &line
            }
        );
        assert_eq!(parse(&wide("ver;\r\n")), Command::Version);
        assert_eq!(parse(&wide("CLS x\r\n")), Command::ClearScreen);
        // And at the characters Windows' cmd splits its internal commands' names at.
        let (up, root) = (wide(".."), wide("\\"));
        assert_eq!(parse(&wide("cd..")), Command::ChangeDirectory(Some(&up)));
        assert_eq!(parse(&wide("cd\\")), Command::ChangeDirectory(Some(&root)));
        assert_eq!(parse(&wide("cd/")), Command::Incorrect);
        assert_eq!(parse(&wide("exit.exe")), Command::Exit(&wide(".exe")));
        assert_eq!(parse(&wide("ver+")), Command::Version);
        assert_eq!(parse(&wide("ver(")), Command::Version);
        assert_eq!(parse(&wide("ver:")), Command::Version);
    }

    #[test]
    fn cd_s_switches() {
        let path = wide("D:\\x");
        assert_eq!(
            parse(&wide("cd /d D:\\x")),
            Command::ChangeDirectory(Some(&path))
        );
        assert_eq!(
            parse(&wide("cd /D \"D:\\x\"")),
            Command::ChangeDirectory(Some(&path))
        );
        assert_eq!(parse(&wide("cd /d")), Command::ChangeDirectory(None));
        assert_eq!(parse(&wide("cd /x")), Command::Incorrect);
        assert_eq!(parse(&wide("cd /dx")), Command::Incorrect);
    }

    #[test]
    fn cls_refuses_a_switch_and_ignores_a_word() {
        assert_eq!(parse(&wide("cls /x")), Command::Incorrect);
        assert_eq!(parse(&wide("cls a,/x")), Command::Incorrect);
        assert_eq!(parse(&wide("cls foo")), Command::ClearScreen);
        assert_eq!(parse(&wide("cls a/x")), Command::ClearScreen);
        assert_eq!(parse(&wide("cls \"/x\"")), Command::ClearScreen);
    }

    #[test]
    fn shift_s_forms() {
        assert_eq!(parse(&wide("shift")), Command::Shift(0));
        assert_eq!(parse(&wide("SHIFT /3")), Command::Shift(3));
        assert_eq!(parse(&wide("shift x")), Command::Shift(0));
        assert_eq!(parse(&wide("shift /9")), Command::Incorrect);
        assert_eq!(parse(&wide("shift /x")), Command::Incorrect);
    }

    #[test]
    fn anything_else_runs_its_first_word() {
        let line = wide("pwd  a\tb");
        assert_eq!(
            parse(&wide("  pwd  a\tb \r\n")),
            Command::Run {
                line: &line,
                word: &wide("pwd")
            }
        );
        // A program's word ends at a delimiter, and at a `/` after its first character, outside
        // quotes.
        for (text, word) in [
            ("a=b c", "a"),
            ("spawnkid,one", "spawnkid"),
            ("x;y", "x"),
            ("cmd/c x", "cmd"),
            ("/? x", "/?"),
            ("\"a,b/c\" d", "\"a,b/c\""),
            ("\"spawn\"kid exit 2", "\"spawn\"kid"),
        ] {
            let line = wide(text);
            assert_eq!(
                parse(&line),
                Command::Run {
                    line: &line,
                    word: &wide(word)
                },
                "{text}"
            );
        }
    }

    #[test]
    fn a_leading_at_goes() {
        let line = wide("pwd");
        assert_eq!(
            parse(&wide("@pwd\r\n")),
            Command::Run {
                line: &line,
                word: &line
            }
        );
        assert_eq!(parse(&wide(" @ @ echo off\r\n")), Command::Echo(Echo::Off));
    }

    #[test]
    fn a_non_ascii_word_is_no_built_in() {
        // U+0130 (İ) lowercases to "i" plus a combining dot: no ASCII match.
        let line = wide("\u{130}");
        assert_eq!(
            parse(&line),
            Command::Run {
                line: &line,
                word: &line
            }
        );
    }

    #[test]
    fn echo_alone_shows_its_state() {
        assert_eq!(parse(&wide("echo\r\n")), Command::Echo(Echo::Show));
        assert_eq!(parse(&wide("ECHO   \r\n")), Command::Echo(Echo::Show));
        assert_eq!(EchoState(true).to_string(), "ECHO is on.\r\n");
        assert_eq!(EchoState(false).to_string(), "ECHO is off.\r\n");
    }

    #[test]
    fn echo_on_and_off_whatever_their_case() {
        assert_eq!(parse(&wide("echo on\r\n")), Command::Echo(Echo::On));
        assert_eq!(parse(&wide("Echo  OFF \r\n")), Command::Echo(Echo::Off));
        let text = wide("on off");
        assert_eq!(
            parse(&wide("echo on off\r\n")),
            Command::Echo(Echo::Text(&text))
        );
    }

    #[test]
    fn echo_prints_what_follows_its_separator() {
        let text = wide(" a  b ");
        assert_eq!(
            parse(&wide("echo  a  b \r\n")),
            Command::Echo(Echo::Text(&text))
        );
        assert_eq!(parse(&wide("echo.\r\n")), Command::Echo(Echo::Text(&[])));
        let text = wide("hi");
        assert_eq!(
            parse(&wide("echo:hi\r\n")),
            Command::Echo(Echo::Text(&text))
        );
        assert_eq!(
            parse(&wide("echo(hi\r\n")),
            Command::Echo(Echo::Text(&text))
        );
        let text = wide("on");
        assert_eq!(
            parse(&wide("echo.on\r\n")),
            Command::Echo(Echo::Text(&text))
        );
        let line = wide("echox");
        assert_eq!(
            parse(&wide("echox\r\n")),
            Command::Run {
                line: &line,
                word: &line
            }
        );
    }

    #[test]
    fn set_keeps_its_argument_s_trailing_blanks() {
        assert_eq!(parse(&wide("set\r\n")), Command::Set(&[]));
        let argument = wide("X=a b  ");
        assert_eq!(parse(&wide("SET   X=a b  \r\n")), Command::Set(&argument));
    }

    #[test]
    fn set_s_forms() {
        assert_eq!(set(&[]), Set::Show(None));
        assert_eq!(set(&wide("  ")), Set::Show(None));
        // The prefix loses one trailing blank and keeps the others, and a `/?` after it goes.
        let prefix = wide("P  ");
        assert_eq!(set(&wide("P   ")), Set::Show(Some(&prefix)));
        let prefix = wide("P");
        assert_eq!(set(&wide("P ")), Set::Show(Some(&prefix)));
        assert_eq!(set(&wide("P /?")), Set::Show(Some(&prefix)));
        assert_eq!(set(&wide("P /?x y")), Set::Show(Some(&prefix)));
        let (name, value) = (wide("X"), wide("a=b "));
        assert_eq!(
            set(&wide("X=a=b ")),
            Set::Assign {
                name: &name,
                value: &value
            }
        );
        assert_eq!(
            set(&wide("X=")),
            Set::Assign {
                name: &name,
                value: &[]
            }
        );
        let (name, value) = (wide("X "), wide(" 1"));
        assert_eq!(
            set(&wide("X = 1")),
            Set::Assign {
                name: &name,
                value: &value
            }
        );
        assert_eq!(set(&wide("=x")), Set::Incorrect);
    }

    #[test]
    fn set_s_quoted_form_ends_at_the_last_quote() {
        let (name, value) = (wide("X"), wide("a \"b\""));
        assert_eq!(
            set(&wide("\"X=a \"b\"\" junk")),
            Set::Assign {
                name: &name,
                value: &value
            }
        );
        let value = wide("1");
        assert_eq!(
            set(&wide("\"X=1")),
            Set::Assign {
                name: &name,
                value: &value
            }
        );
    }

    #[test]
    fn set_lists_by_prefix_and_never_a_drive_s_directory() {
        assert!(listed(&wide("PATH=C:\\"), None));
        assert!(!listed(&wide("=C:=C:\\"), None));
        assert!(listed(&wide("PATH=C:\\"), Some(&wide("pa"))));
        assert!(listed(&wide("PATH=C:\\"), Some(&wide("path"))));
        assert!(!listed(&wide("PATH=C:\\"), Some(&wide("pathe"))));
        assert!(!listed(&wide("PATH=C:\\"), Some(&wide("x"))));
        assert!(!listed(&wide("=C:=C:\\"), Some(&wide("=C"))));
        assert_eq!(
            NotDefined(&wide("P")).to_string(),
            "Environment variable P not defined\r\n"
        );
    }

    #[test]
    fn an_entry_s_value_by_its_name() {
        let entry = wide("Path=C:\\a=b");
        assert_eq!(value_of(&entry, &wide("PATH")), Some(&wide("C:\\a=b")[..]));
        assert_eq!(value_of(&entry, &wide("PAT")), None);
        assert_eq!(value_of(&entry, &wide("PATHS")), None);
        assert_eq!(value_of(&wide("Path="), &wide("path")), Some(&[][..]));
    }

    #[test]
    fn path_s_forms() {
        assert_eq!(parse(&wide("path\r\n")), Command::Path(None));
        let argument = wide(";");
        assert_eq!(parse(&wide("PATH ; \r\n")), Command::Path(Some(&argument)));
        assert!(clears_path(&argument));
        let argument = wide("C:\\a;C:\\b");
        assert_eq!(
            parse(&wide("path C:\\a;C:\\b\r\n")),
            Command::Path(Some(&argument))
        );
        assert_eq!(
            parse(&wide("path=C:\\a;C:\\b\r\n")),
            Command::Path(Some(&argument))
        );
        assert!(!clears_path(&argument));
    }

    #[test]
    fn prompt_s_forms() {
        assert_eq!(parse(&wide("prompt\r\n")), Command::Prompt(None));
        assert_eq!(parse(&wide("prompt  \r\n")), Command::Prompt(None));
        let argument = wide("$p$g ");
        assert_eq!(
            parse(&wide("PROMPT $p$g \r\n")),
            Command::Prompt(Some(&argument))
        );
        assert_eq!(
            parse(&wide("prompt=$p$g \r\n")),
            Command::Prompt(Some(&argument))
        );
    }

    #[test]
    fn type_s_names() {
        let names: Vec<String> = Names(&wide(" a.txt  \"b c.txt\" d")).map(narrow).collect();
        assert_eq!(names, ["a.txt", "b c.txt", "d"]);
        assert_eq!(Names(&wide("   ")).count(), 0);
        let names: Vec<String> = Names(&wide("\"open")).map(narrow).collect();
        assert_eq!(names, ["open"]);
        let argument = wide("a b");
        assert_eq!(parse(&wide("type a b\r\n")), Command::Type(&argument));
    }

    #[test]
    fn the_command_line_ends_with_a_nul() {
        let mut buffer = [0xFFFF; 8];
        let command = command_line(&wide("pwd x"), &wide("pwd"), &mut buffer).unwrap();
        assert_eq!(command, wide("pwd x\0"));
        assert!(command_line(&wide("12345678"), &wide("1"), &mut buffer).is_none());
        assert_eq!(
            command_line(&wide("1234567"), &wide("1234567"), &mut buffer)
                .unwrap()
                .len(),
            8
        );
    }

    #[test]
    fn a_blank_follows_a_word_ended_by_another_delimiter() {
        let mut buffer = [0; 32];
        let line = |line: &str, word: &str, buffer: &mut [u16]| {
            narrow(command_line(&wide(line), &wide(word), buffer).unwrap())
        };
        assert_eq!(line("x,one", "x", &mut buffer), "x ,one\0");
        assert_eq!(line("cmd/c y", "cmd", &mut buffer), "cmd /c y\0");
        assert_eq!(line("x  a  b", "x", &mut buffer), "x  a  b\0");
        assert_eq!(line("\"x\"y z", "\"x\"y", &mut buffer), "\"x\"y z\0");
        assert_eq!(line("x", "x", &mut buffer), "x\0");
    }
}
