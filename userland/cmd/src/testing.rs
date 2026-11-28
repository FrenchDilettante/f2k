//! The host tests' text helpers, shared by the shell's modules: a test's `&str` as the UTF-16 units
//! the shell reads, and units read back as a `String`. The programs keep off rtl, so the shell has
//! its own (rtl's `testing` module has the same two, with the NUL-terminated forms besides). The
//! fake environments keep their variables through [`variables_of`] and answer through [`look_up`]
//! and [`put`]; the expansion's tests share [`Fake`], an environment with files, and their
//! helpers.

use std::collections::BTreeMap;

use crate::{expand, Arguments, Time, TooLong, Unexpanded, Variables};

/// `text`'s UTF-16 units, without a terminator.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `units` as a `String`; the test fails on a lone surrogate.
pub fn narrow(units: &[u16]) -> String {
    String::from_utf16(units).unwrap()
}

/// `text` into a variable's `value` buffer, as the shell's environment answers: its length in
/// units, or [`TooLong`] when the buffer has no room for it.
pub fn put(text: &str, value: &mut [u16]) -> Result<usize, TooLong> {
    let units = wide(text);
    value
        .get_mut(..units.len())
        .ok_or(TooLong)?
        .copy_from_slice(&units);
    Ok(units.len())
}

/// The `(name, value)` pairs as a fake environment's variables, the names upper-cased.
pub fn variables_of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| (name.to_uppercase(), value.to_string()))
        .collect()
}

/// The variable `name` (compared upper-cased) of `variables` into `value`, as [`put`] answers;
/// none when it is not set.
pub fn look_up(
    variables: &BTreeMap<String, String>,
    name: &[u16],
    value: &mut [u16],
) -> Result<Option<usize>, TooLong> {
    match variables.get(&narrow(name).to_uppercase()) {
        Some(text) => put(text, value).map(Some),
        None => Ok(None),
    }
}

/// An environment for the expansion's tests: names compared upper-cased, and files by their
/// full paths, upper-cased, with their attributes and sizes (each last written at [`TIME`]),
/// and their short paths.
pub struct Fake {
    pub variables: BTreeMap<String, String>,
    pub directory: String,
    pub files: BTreeMap<String, (u32, u64)>,
    pub short: BTreeMap<String, String>,
}

impl Fake {
    pub fn new(variables: &[(&str, &str)]) -> Fake {
        Fake {
            variables: variables_of(variables),
            directory: "C:\\WINNT".to_string(),
            files: BTreeMap::new(),
            short: BTreeMap::new(),
        }
    }
}

impl Variables for Fake {
    fn get(&mut self, name: &[u16], value: &mut [u16]) -> Result<Option<usize>, TooLong> {
        look_up(&self.variables, name, value)
    }

    fn current_directory(&mut self, value: &mut [u16]) -> Result<usize, TooLong> {
        put(&self.directory.clone(), value)
    }

    fn time(&mut self) -> Time {
        TIME
    }

    fn random(&mut self) -> u16 {
        12345
    }

    fn command_line(&self) -> &[u16] {
        &COMMAND_LINE
    }

    fn full_path(&mut self, name: &[u16], value: &mut [u16]) -> Option<usize> {
        let name = narrow(name);
        let full = if name.get(1..2) == Some(":") {
            name
        } else {
            format!("{}\\{name}", self.directory)
        };
        put(&full, value).ok()
    }

    fn file(&mut self, path: &[u16]) -> Option<(u32, u64)> {
        self.files.get(&narrow(path).to_uppercase()).copied()
    }

    fn short_path(&mut self, path: &[u16], value: &mut [u16]) -> Option<usize> {
        let short = self.short.get(&narrow(path).to_uppercase())?;
        put(short, value).ok()
    }

    fn written(&mut self, path: &[u16]) -> Option<Time> {
        self.file(path).map(|_| TIME)
    }
}

/// The shell's command line, as the fake environment gives it.
const COMMAND_LINE: [u16; 3] = [b'c' as u16, b'm' as u16, b'd' as u16];

pub fn expanded(line: &str, errorlevel: u32, fake: &mut Fake) -> Result<String, Unexpanded> {
    let mut buffer = [0; 64];
    expand(&wide(line), errorlevel, None, fake, &mut buffer).map(narrow)
}

/// `line` expanded in a batch whose arguments are `arguments`, found as `C:\\D\\t.cmd`.
pub fn in_batch(line: &str, arguments: &str, fake: &mut Fake) -> String {
    let arguments = wide(arguments);
    let path = wide("C:\\D\\t.cmd");
    in_shifted_batch(line, Arguments::new(&arguments, &path), fake)
}

/// `line` expanded in a batch whose arguments are `arguments`.
pub fn in_shifted_batch(line: &str, arguments: Arguments<'_>, fake: &mut Fake) -> String {
    let mut buffer = [0; 128];
    narrow(expand(&wide(line), 7, Some(&arguments), fake, &mut buffer).unwrap())
}

/// Tuesday 3 November 2026, 18:31:59.123.
pub const TIME: Time = Time {
    year: 2026,
    month: 11,
    weekday: 2,
    day: 3,
    hour: 18,
    minute: 31,
    second: 59,
    milliseconds: 123,
};
