//! cmd: F2K's command interpreter, Windows 2000's cmd.exe with its command extensions on. Started
//! with `/C` or `/K` (src/switches.rs) it runs a command line first; interactively it prompts as
//! the PROMPT variable says (`$P$G` without one) and reads lines from the console, or from the
//! file or pipe its standard input is. Each line has its `%NAME%` variables expanded, then is read
//! as src/syntax.rs says: commands joined by `&`, `&&`, `||` and `|`, groups in parentheses,
//! redirections. Each command either runs a built-in (`call`, `cd` or `chdir`, `cls`, `echo`,
//! `endlocal`, `exit`, `path`, `prompt`, `rem`, `set`, `setlocal`, `shift`, `type`, `ver`; with
//! delayed expansion on, its `!NAME!` replaced first: [`delayed`]) or names a program, found as
//! cmd.exe finds one (src/search.rs): a Windows program is started and waited for, a batch file
//! (src/batch.rs) runs its lines in the shell. `if`, `for` and `goto` and its labels are the
//! batch language's control flow (src/flow/). The program (src/main.rs) makes the calls; this
//! library reads the lines and says what is printed.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod arith;
pub mod batch;
pub mod builtins;
mod command;
pub mod control;
mod expand;
pub mod flow;
pub mod help;
pub mod locals;
mod messages;
mod prompt;
pub mod search;
pub mod switches;
pub mod syntax;
#[cfg(test)]
mod testing;
mod text;

pub use command::*;
pub use expand::*;
pub use messages::*;
pub use prompt::*;
pub use text::*;

/// The longest command line, in characters, as Microsoft documents it (2,047 on Windows 2000 and
/// NT 4.0, 8,191 from XP on): a line typed, read or given to `/C`, expanded or not; a batch file's
/// line is cut there.
pub const MAX_LINE: usize = 2047;

/// The units a line read holds: [`MAX_LINE`], and its line break (CR LF).
pub const LINE: usize = MAX_LINE + 2;

/// The longest line a typed command line or `/C`'s string may expand to: one more than a batch
/// file's line ([`MAX_LINE`]), whose line break Windows 2000's cmd reads into the same 2,048
/// characters. batline's capture runs a `/C` string of 2,048 characters, where a batch file's
/// line of 2,048 is too long; batlong's refuses one of 3,000 (`The input line is too long.`).
pub const MAX_COMMAND: usize = 2048;

/// The units a PROMPT variable's value is read into: a longer one prompts as the default does.
pub const PROMPT_TEXT: usize = 512;

/// The exit code when the standard input cannot be read.
pub const FAILED: u32 = 1;

/// The version the shell names: the banner's line, and `ver`'s and `$V`'s text. Windows 2000's
/// cmd names Microsoft's product here; F2K names its own, with the version it implements.
pub const VERSION: &str = "F2K [Version 5.00.2195]";

/// What the shell prints as it starts, before its first prompt: [`VERSION`]'s line.
pub const BANNER: &str = "F2K [Version 5.00.2195]\r\n";

/// The prompt without a PROMPT variable: the current directory, then `>`.
pub const DEFAULT_PROMPT: &str = "$P$G";

/// What `cd` prints when SetCurrentDirectoryW refuses the path, whatever the failure (Windows
/// 2000's text for ERROR_PATH_NOT_FOUND).
pub const PATH_NOT_FOUND: &str = "The system cannot find the path specified.\r\n";

/// Windows 2000's text for ERROR_FILE_NOT_FOUND.
pub const FILE_NOT_FOUND: &str = "The system cannot find the file specified.\r\n";

/// What a built-in prints when its arguments make no sense.
pub const SYNTAX: &str = "The syntax of the command is incorrect.\r\n";

/// What the shell prints when a line's variables expand past a line's units.
pub const TOO_LONG: &str = "The input line is too long.\r\n";

/// What `path` prints without a PATH variable.
pub const NO_PATH: &str = "No Path\r\n";

/// The Win32 errors CreateProcessW fails with when there is no such program, which the shell
/// reports as a command not recognized: ERROR_FILE_NOT_FOUND and ERROR_PATH_NOT_FOUND.
pub const NO_SUCH_PROGRAM: [u32; 2] = [2, 3];

/// The ERRORLEVEL a command not recognized leaves (Windows' cmd's 9009).
pub const NOT_RECOGNIZED: u32 = 9009;

/// The variable the prompt's text comes from.
pub const PROMPT: &str = "PROMPT";

/// The variable `path` shows and sets.
pub const PATH: &str = "PATH";

/// What the shell keeps between commands.
pub struct State {
    /// ERRORLEVEL: a program's exit code, or the code a built-in leaves (see
    /// [`clears_errorlevel`]).
    pub errorlevel: u32,
    /// The last command's return code: a program's exit code, 9009 for a command not recognized,
    /// a built-in's 0 when it succeeds and 1 when it fails, a batch file's its last command's. It
    /// is what `/C` ends with, and it is not the ERRORLEVEL: `echo` returns 0 and keeps the
    /// ERRORLEVEL, and `exit /b 3` sets the ERRORLEVEL to 3 and returns 0, so that a script ending
    /// with it ends `cmd /c` with 0, as Windows 2000's does.
    pub return_code: u32,
    /// Whether echo is on (`echo on`, `echo off`): off, the shell prompts with nothing.
    pub echo: bool,
    /// Whether the next prompt follows an empty line, as it does after a command. An empty line,
    /// an abandoned one and `cls` leave none.
    pub spaced: bool,
    /// The directories `pushd` saved, for `popd`.
    pub directories: builtins::console::Directories,
    /// The path of the last program the shell found, or the line of the last label `goto` or
    /// `call` went to, and its length: what Windows 2000's cmd names as unexpected when a batch
    /// file's line expands past [`MAX_LINE`] (see [`syntax::FATAL`], [`State::keep_label`]).
    pub found: [u16; FOUND],
    pub found_length: usize,
    /// Whether delayed expansion is on (`/V:ON`, `setlocal ENABLEDELAYEDEXPANSION`).
    pub delayed: bool,
    /// Whether command extensions are on (`/E:OFF`, `setlocal DISABLEEXTENSIONS` turn them off):
    /// kept and put back by `setlocal` and `endlocal` only, as F2K's are always on.
    pub extensions: bool,
}

/// The units [`State::found`] keeps: a path's.
pub const FOUND: usize = 260;

impl Default for State {
    /// The shell as it starts: echo on, ERRORLEVEL 0, the first prompt after an empty line (below
    /// the banner).
    fn default() -> Self {
        State {
            errorlevel: 0,
            return_code: 0,
            echo: true,
            spaced: true,
            directories: builtins::console::Directories::default(),
            found: [0; FOUND],
            found_length: 0,
            delayed: false,
            extensions: true,
        }
    }
}

impl State {
    /// The line of the label a batch file went to, its line break (CR LF) after it, kept in
    /// [`State::found`] in the place of the last program's path, as Windows 2000's cmd reads a
    /// label into the buffer it names as unexpected: batlong's capture, a line too long right
    /// after `goto set3`, prints `:set3`, a line break, then ` was unexpected at this time.`.
    pub fn keep_label(&mut self, line: &[u16]) {
        let mut length = 0;
        for &unit in line.iter().chain(&[u16::from(b'\r'), LF]) {
            if let Some(slot) = self.found.get_mut(length) {
                *slot = unit;
                length += 1;
            }
        }
        self.found_length = length;
    }

    /// A program ended with `code`: its return code and the ERRORLEVEL.
    pub fn ended(&mut self, code: u32) {
        self.return_code = code;
        self.errorlevel = code;
    }

    /// A built-in failed: it returns 1, and the ERRORLEVEL becomes 1.
    pub fn failed(&mut self) {
        self.ended(1);
    }

    /// No program goes by a command's word: it returns 1, as Windows 2000's cmd's does (`cmd /c`
    /// of it ends with 1, and `call` of it leaves the ERRORLEVEL 1), and the ERRORLEVEL becomes
    /// [`NOT_RECOGNIZED`].
    pub fn not_recognized(&mut self) {
        self.return_code = 1;
        self.errorlevel = NOT_RECOGNIZED;
    }
}

/// Whether `command`, a built-in, sets the ERRORLEVEL to 0 when it succeeds (its failures set it
/// to 1). `cd`, `type` and `ver` always do; `set`, `path` and `prompt` only when the batch file run
/// from the prompt (or `/C`'s string) is a `.cmd` (`in_cmd_script`), whatever the batch files it
/// calls are named (a `.bat` called from a `.cmd` clears it), as Windows 2000 documents and does;
/// `echo`, `rem` and `cls` never touch it. Programs, `call` and `exit` set it their own way.
pub fn clears_errorlevel(command: &Command<'_>, in_cmd_script: bool) -> bool {
    match command {
        Command::ChangeDirectory(_) | Command::Type(_) | Command::Version => true,
        Command::Set(_) | Command::Path(_) | Command::Prompt(_) => in_cmd_script,
        Command::Builtin(builtin) => builtin.clears_errorlevel(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{narrow, wide};

    #[test]
    fn a_label_s_line_is_kept_as_what_a_line_too_long_names() {
        let mut state = State::default();
        state.keep_label(&wide(":set3"));
        assert_eq!(narrow(&state.found[..state.found_length]), ":set3\r\n");
        state.keep_label(&wide(&"x".repeat(FOUND + 5)));
        assert_eq!(state.found_length, FOUND);
    }

    #[test]
    fn the_state_as_the_shell_starts() {
        let state = State::default();
        assert_eq!(
            (
                state.errorlevel,
                state.return_code,
                state.echo,
                state.spaced
            ),
            (0, 0, true, true)
        );
    }

    #[test]
    fn a_program_s_code_is_both_a_built_in_s_failure_is_1() {
        let mut state = State::default();
        state.ended(0xFFFF_FFFF);
        assert_eq!((state.errorlevel, state.return_code), (u32::MAX, u32::MAX));
        state.failed();
        assert_eq!((state.errorlevel, state.return_code), (1, 1));
    }

    #[test]
    fn a_command_not_recognized_returns_1_its_errorlevel_9009() {
        let mut state = State::default();
        state.not_recognized();
        assert_eq!((state.return_code, state.errorlevel), (1, NOT_RECOGNIZED));
    }

    #[test]
    fn which_built_ins_clear_the_errorlevel_when_they_succeed() {
        let clears = |line: &str, cmd_script| clears_errorlevel(&parse(&wide(line)), cmd_script);
        // batver: ERRORLEVEL 0 after ver; cd and type, as ver, whatever the script.
        for line in ["ver", "cd", "cd x", "type a"] {
            assert!(clears(line, false) && clears(line, true), "{line}");
        }
        // batset: ERRORLEVEL 1 before `set BATSX=3` in a .cmd script, 0 after; a .bat file and
        // the prompt keep it.
        for line in ["set X=3", "set X", "path x", "prompt $g"] {
            assert!(clears(line, true) && !clears(line, false), "{line}");
        }
        // batlevel: ERRORLEVEL 3 after an echo.
        for line in ["echo x", "echo", "rem x", "cls", "exit /b", "call x", "x"] {
            assert!(!clears(line, true) && !clears(line, false), "{line}");
        }
    }

    #[test]
    fn the_banner_names_f2k() {
        assert_eq!(BANNER, "F2K [Version 5.00.2195]\r\n");
        assert_eq!(BANNER, format!("{VERSION}\r\n"));
    }
}
