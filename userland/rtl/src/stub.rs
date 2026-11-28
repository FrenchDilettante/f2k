//! The stubs: exports that exist so programs load, and the paths of implemented exports F2K does
//! not handle yet. Either way the call fails the way the platform's API fails, and says so on the
//! debugger's channel (DbgPrint: the kernel writes it to COM1) with every argument it was given, so
//! the log shows which paths callers take.
//!
//! An export's [`Entry`] is generated from its spec (tools/exportgen: its name, its arguments'
//! kinds and names, its failure return); a stubbed export's generated body hands its arguments to
//! its DLL's stub routine, as does an implemented export's code on a path it does not handle (with
//! a reason of its own). This module writes the line ([`describe`]), and sends it and fails
//! ([`stubbed`]) through the DLL's own imports ([`Imports`]).
//!
//! The line: `stub <dll>.<Export>(<name>=<value>, ...): <reason>`, at most [`LINE_BYTES`] bytes
//! (DbgPrint's buffer), each value as its kind shows it:
//!
//! - `u32`, `handle`: hexadecimal (`0x10`, `0` for zero); `i32`: decimal; `bool`: TRUE or FALSE;
//! - a pointer: `NULL`, or its address in eight hex digits;
//! - a `u64`: hexadecimal;
//! - a string: `NULL`, or quoted (`"C:\\x.txt"`, a quote or a backslash escaped, a byte outside
//!   printable ASCII as `\xNN`, a wide unit outside it as `\u{NNNN}`), cut after [`STRING_UNITS`]
//!   units (`"..."...`); a string whose memory cannot be read shows its address and `(unreadable)`;
//! - the variable arguments of a cdecl export: `...`.
//!
//! An implemented path a program may take over and over (a message, a paint) logs its case once per
//! process: its site keeps a [`Logged`] set of the cases it has logged.

use core::ffi::CStr;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicU32, Ordering};

/// The longest line: DbgPrint's buffer.
pub const LINE_BYTES: usize = 512;

/// The most units of a string the line shows.
pub const STRING_UNITS: usize = 96;

/// An argument's kind, as its export's spec declares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    U32,
    I32,
    Bool,
    Handle,
    Ptr,
    U64,
    StrA,
    StrW,
    /// A cdecl export's variable arguments (`...`): nothing is read for them.
    Varargs,
}

/// What an export returns when it fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fails {
    /// Its failure value (a function's `FALSE`, `NULL`, `INVALID_HANDLE_VALUE`...).
    Value(u32),
    /// It returns nothing: a stub returns, having no failure to report.
    Void,
    /// It cannot fail (it never returns, or has no failure to report): a stub raises instead.
    Never,
}

/// An export, as its spec declares it.
#[derive(Debug)]
pub struct Entry {
    pub dll: &'static str,
    pub name: &'static str,
    /// Its arguments, first first: kind and name.
    pub args: &'static [(Kind, &'static str)],
    pub fails: Fails,
}

/// The caller's memory, as the line reads it: whether the page holding an address can be read.
///
/// # Safety
///
/// `readable` answers true only for an address whose byte can be read when it answers (the
/// callers then read it, as on the platform, where a page freed meanwhile faults the caller).
pub unsafe trait Memory {
    fn readable(&self, address: usize) -> bool;

    /// The unit at `at` (a UTF-16 unit, at any alignment, when `wide`; a byte otherwise), when its
    /// pages can be read: a unit straddling a page boundary needs both.
    fn unit(&self, at: usize, wide: bool) -> Option<u16> {
        let last = at.checked_add(usize::from(wide))?;
        if !self.readable(at) || !self.readable(last) {
            return None;
        }
        if wide {
            // SAFETY: both of the unit's bytes can be read (the trait's contract).
            return Some(unsafe { (at as *const u16).read_unaligned() });
        }
        // SAFETY: the byte can be read (the trait's contract).
        Some(u16::from(unsafe { (at as *const u8).read() }))
    }
}

/// The lowest address a process maps: below it, 64 KiB no call reads (Windows keeps them free).
pub const LOWEST_MAPPED: usize = 0x1_0000;

/// Whether a page NtQueryVirtualMemory describes (its MEMORY_BASIC_INFORMATION's State and
/// Protect) can be read: committed, neither no-access nor a guard page.
pub fn readable(state: u32, protect: u32) -> bool {
    const MEM_COMMIT: u32 = 0x1000;
    const PAGE_NOACCESS: u32 = 0x01;
    const PAGE_GUARD: u32 = 0x100;
    state == MEM_COMMIT && protect != 0 && protect & (PAGE_NOACCESS | PAGE_GUARD) == 0
}

/// Write the line for a call to `entry` with `args` (one value per argument, in order) to `out`,
/// ending with `reason`.
pub fn describe(
    entry: &Entry,
    reason: impl fmt::Display,
    args: &[u64],
    memory: &impl Memory,
    out: &mut impl Write,
) -> fmt::Result {
    write!(out, "stub {}.{}(", entry.dll, entry.name)?;
    let mut values = args.iter();
    for (index, &(kind, name)) in entry.args.iter().enumerate() {
        if index > 0 {
            out.write_str(", ")?;
        }
        if kind == Kind::Varargs {
            out.write_str("...")?;
            continue;
        }
        let value = values.next().copied().unwrap_or(0);
        write!(out, "{name}=")?;
        value_of(kind, value, memory, out)?;
    }
    write!(out, "): {reason}")
}

/// What a DLL's stub routine reaches through that DLL's own imports (each system DLL reaches ntdll
/// and kernel32 through its own): the memory the line reads, DbgPrint, the last error, and what an
/// export that cannot fail does instead. [`stubbed`], [`unhandled`] and [`unhandled_once`] are its
/// routine, the same for every DLL.
pub trait Imports {
    /// The caller's memory, as the line reads it (probed, or as NtQueryVirtualMemory describes it).
    type Memory: Memory;
    const MEMORY: Self::Memory;
    /// Hand the line to ntdll's DbgPrint.
    fn debug_print(line: &CStr);
    /// Set the calling thread's last error.
    fn set_last_error(code: u32);
    /// End a call to `entry`, an export that cannot fail (`never`): a raise of
    /// STATUS_NOT_IMPLEMENTED, or an invalid opcode where the DLL imports no raise.
    fn cannot_fail(entry: &Entry) -> !;
}

/// Log the call to `entry` with `args` (one value per argument, in order) and `reason`, then fail
/// as `entry` fails: its failure value and the last error ERROR_CALL_NOT_IMPLEMENTED; nothing for
/// an export that returns nothing; [`Imports::cannot_fail`] for one that cannot fail.
pub fn stubbed<I: Imports>(entry: &Entry, reason: impl fmt::Display, args: &[u64]) -> u32 {
    unhandled::<I>(entry, reason, args);
    match entry.fails {
        Fails::Value(value) => {
            I::set_last_error(crate::winerror::ERROR_CALL_NOT_IMPLEMENTED);
            value
        }
        Fails::Void => 0,
        Fails::Never => I::cannot_fail(entry),
    }
}

/// Log the call to `entry` with `args` and `reason`, the case of it F2K does not handle yet: the
/// line alone, the call's outcome left to its code (no last error set, nothing answered).
pub fn unhandled<I: Imports>(entry: &Entry, reason: impl fmt::Display, args: &[u64]) {
    let mut line = Line::new();
    let _ = describe(entry, reason, args, &I::MEMORY, &mut line);
    if let Ok(text) = CStr::from_bytes_until_nul(line.terminated()) {
        I::debug_print(text);
    }
}

/// [`unhandled`] once per process for the case `key` of a site's `logged` set: a path a program
/// may take in a loop (a message, a paint) logs each of its cases once.
pub fn unhandled_once<I: Imports, const N: usize>(
    logged: &Logged<N>,
    key: u32,
    entry: &Entry,
    reason: impl fmt::Display,
    args: &[u64],
) {
    if logged.first(key) {
        unhandled::<I>(entry, reason, args);
    }
}

fn value_of(kind: Kind, value: u64, memory: &impl Memory, out: &mut impl Write) -> fmt::Result {
    let word = value as usize;
    match kind {
        Kind::U32 | Kind::Handle | Kind::U64 => {
            if value == 0 {
                out.write_str("0")
            } else {
                write!(out, "{value:#X}")
            }
        }
        Kind::I32 => write!(out, "{}", value as u32 as i32),
        Kind::Bool => out.write_str(if value as u32 != 0 { "TRUE" } else { "FALSE" }),
        Kind::Ptr => pointer(word, out),
        Kind::StrA | Kind::StrW => {
            if word == 0 {
                return out.write_str("NULL");
            }
            string(word, kind == Kind::StrW, memory, out)
        }
        Kind::Varargs => out.write_str("..."),
    }
}

fn pointer(address: usize, out: &mut impl Write) -> fmt::Result {
    if address == 0 {
        out.write_str("NULL")
    } else {
        write!(out, "0x{address:08X}")
    }
}

/// A string at `address`, quoted, read unit by unit while its pages can be read.
fn string(address: usize, wide: bool, memory: &impl Memory, out: &mut impl Write) -> fmt::Result {
    let unit_bytes = if wide { 2 } else { 1 };
    let unit = |index: usize| memory.unit(address.checked_add(index * unit_bytes)?, wide);
    let Some(first) = unit(0) else {
        pointer(address, out)?;
        return out.write_str(" (unreadable)");
    };
    out.write_char('"')?;
    let mut index = 0;
    let mut current = Some(first);
    while let Some(value) = current {
        if value == 0 {
            return out.write_char('"');
        }
        if index == STRING_UNITS {
            return out.write_str("\"...");
        }
        match value {
            0x22 => out.write_str("\\\"")?,
            0x5C => out.write_str("\\\\")?,
            0x20..=0x7E => out.write_char(value as u8 as char)?,
            _ if wide => write!(out, "\\u{{{value:04X}}}")?,
            _ => write!(out, "\\x{value:02X}")?,
        }
        index += 1;
        current = unit(index);
    }
    // The string runs into memory that cannot be read.
    out.write_str("\"... (unreadable)")
}

/// The cases a log site has logged: up to `N` keys (a message's number, a flag, a class's ordinal;
/// any value but `u32::MAX`), each answered "first" once. A process's DLL keeps one in a static
/// beside the site, so the site logs each case once per process; a full set logs no new case, so
/// a site hit in a loop never floods the log. Two threads asking for one new key at once may
/// both be told it is the first: a second line, never a lost one.
pub struct Logged<const N: usize>([AtomicU32; N]);

impl<const N: usize> Default for Logged<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Logged<N> {
    pub const fn new() -> Self {
        Self([const { AtomicU32::new(0) }; N])
    }

    /// Whether `key` is logged for the first time: true once, false after (and false for every
    /// new key once the set is full).
    pub fn first(&self, key: u32) -> bool {
        // A slot holds its key plus one: 0 marks it free.
        let stored = key.wrapping_add(1);
        for slot in &self.0 {
            match slot.compare_exchange(0, stored, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return true,
                Err(held) if held == stored => return false,
                Err(_) => {}
            }
        }
        false
    }
}

/// A fixed buffer the line is written into: what does not fit is dropped, the cut marked with
/// `...`.
pub struct Line {
    bytes: [u8; LINE_BYTES],
    length: usize,
    cut: bool,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    pub const fn new() -> Self {
        Self {
            bytes: [0; LINE_BYTES],
            length: 0,
            cut: false,
        }
    }

    /// The line's bytes as written, a cut marked with `...`: what DbgPrint hands the kernel (its
    /// text exactly as formatted — the caller writes any LF it wants, as on Windows).
    pub fn shown(&mut self) -> &[u8] {
        let room = LINE_BYTES - 2;
        if self.cut {
            self.length = room - 3;
            self.bytes[self.length..room].copy_from_slice(b"...");
            self.length = room;
            self.cut = false;
        }
        &self.bytes[..self.length]
    }

    /// The line's bytes, with a final LF, and a NUL after it (for a C caller): the room for
    /// both is kept.
    pub fn terminated(&mut self) -> &[u8] {
        self.shown();
        self.bytes[self.length] = b'\n';
        self.bytes[self.length + 1] = 0;
        &self.bytes[..self.length + 2]
    }

    /// The text written so far (empty if DbgPrint's bytes are not UTF-8).
    pub fn text(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.length]).unwrap_or("")
    }
}

/// DbgPrint's text, bytes as they come (a code page's, not UTF-8).
impl crate::printf::Sink for Line {
    fn put(&mut self, bytes: &[u8]) {
        let room = LINE_BYTES - 2;
        let fits = bytes.len().min(room - self.length);
        self.bytes[self.length..self.length + fits].copy_from_slice(&bytes[..fits]);
        self.length += fits;
        self.cut |= fits < bytes.len();
    }
}

impl Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let room = LINE_BYTES - 2;
        for character in text.chars() {
            let mut encoded = [0u8; 4];
            let encoded = character.encode_utf8(&mut encoded).as_bytes();
            if self.length + encoded.len() > room {
                self.cut = true;
                return Ok(());
            }
            self.bytes[self.length..self.length + encoded.len()].copy_from_slice(encoded);
            self.length += encoded.len();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::wide_z;

    /// Every address but the null page can be read, or none past a limit.
    struct Host(usize);

    // SAFETY: the tests hand over only their own addresses below the limit.
    unsafe impl Memory for Host {
        fn readable(&self, address: usize) -> bool {
            address >= 0x1000 && address < self.0
        }
    }

    #[test]
    fn readable_pages_are_committed_and_accessible() {
        assert!(readable(0x1000, 0x04));
        assert!(readable(0x1000, 0x02));
        assert!(!readable(0x2000, 0x04)); // reserved
        assert!(!readable(0x1000, 0x01)); // no access
        assert!(!readable(0x1000, 0x104)); // a guard page
        assert!(!readable(0x1_0000, 0));
    }

    const ALL: Host = Host(usize::MAX);

    const CREATE: Entry = Entry {
        dll: "kernel32",
        name: "CreateProcessW",
        args: &[
            (Kind::StrW, "lpApplicationName"),
            (Kind::StrW, "lpCommandLine"),
            (Kind::Ptr, "lpProcessAttributes"),
            (Kind::Bool, "bInheritHandles"),
            (Kind::U32, "dwCreationFlags"),
            (Kind::I32, "count"),
            (Kind::Handle, "hFile"),
        ],
        fails: Fails::Value(0),
    };

    fn line(
        entry: &Entry,
        reason: impl fmt::Display,
        args: &[u64],
        memory: &impl Memory,
    ) -> String {
        let mut out = String::new();
        describe(entry, reason, args, memory, &mut out).unwrap();
        out
    }

    #[test]
    fn every_argument_shows_as_its_kind() {
        let command = wide_z("hello.exe \"two words\" c:\\x é");
        let args = [
            0,
            command.as_ptr() as u64,
            0,
            1,
            0x10,
            -2i32 as u32 as u64,
            0x24,
        ];
        assert_eq!(
            line(&CREATE, "not yet implemented", &args, &ALL),
            "stub kernel32.CreateProcessW(lpApplicationName=NULL, \
             lpCommandLine=\"hello.exe \\\"two words\\\" c:\\\\x \\u{00E9}\", \
             lpProcessAttributes=NULL, bInheritHandles=TRUE, dwCreationFlags=0x10, count=-2, \
             hFile=0x24): not yet implemented"
        );
    }

    #[test]
    fn narrow_strings_escape_their_bytes() {
        const OPEN: Entry = Entry {
            dll: "kernel32",
            name: "CreateFileA",
            args: &[
                (Kind::StrA, "lpFileName"),
                (Kind::Ptr, "lpSecurityAttributes"),
            ],
            fails: Fails::Value(u32::MAX),
        };
        let name = b"caf\xe9\t.txt\0";
        let args = [name.as_ptr() as u64, 0x0012_FF40];
        assert_eq!(
            line(&OPEN, "FILE_FLAG_OVERLAPPED", &args, &ALL),
            "stub kernel32.CreateFileA(lpFileName=\"caf\\xE9\\x09.txt\", \
             lpSecurityAttributes=0x0012FF40): FILE_FLAG_OVERLAPPED"
        );
    }

    #[test]
    fn long_strings_are_cut() {
        const ONE: Entry = Entry {
            dll: "k",
            name: "F",
            args: &[(Kind::StrA, "s")],
            fails: Fails::Void,
        };
        let long = [b'a'; STRING_UNITS + 10]
            .iter()
            .copied()
            .chain([0])
            .collect::<Vec<u8>>();
        let shown = line(&ONE, "r", &[long.as_ptr() as u64], &ALL);
        assert_eq!(
            shown,
            format!("stub k.F(s=\"{}\"...): r", "a".repeat(STRING_UNITS))
        );
    }

    #[test]
    fn unreadable_strings_show_their_address() {
        const ONE: Entry = Entry {
            dll: "k",
            name: "F",
            args: &[(Kind::StrW, "s")],
            fails: Fails::Never,
        };
        assert_eq!(
            line(&ONE, "r", &[0x10], &ALL),
            "stub k.F(s=0x00000010 (unreadable)): r"
        );
        // A string running into memory that cannot be read.
        const NARROW: Entry = Entry {
            dll: "k",
            name: "F",
            args: &[(Kind::StrA, "s")],
            fails: Fails::Never,
        };
        let text = b"abc";
        let limit = Host(text.as_ptr() as usize + 2);
        assert_eq!(
            line(&NARROW, "r", &[text.as_ptr() as u64], &limit),
            "stub k.F(s=\"ab\"... (unreadable)): r"
        );
    }

    #[test]
    fn variable_arguments_are_not_read() {
        const PRINT: Entry = Entry {
            dll: "ntdll",
            name: "DbgPrint",
            args: &[(Kind::StrA, "Format"), (Kind::Varargs, "")],
            fails: Fails::Value(0xC000_0002),
        };
        let format = b"%I64x\0";
        assert_eq!(
            line(
                &PRINT,
                "the conversion %I64x",
                &[format.as_ptr() as u64],
                &ALL
            ),
            "stub ntdll.DbgPrint(Format=\"%I64x\", ...): the conversion %I64x"
        );
    }

    /// A reason may be formatted, as an implemented path's names its case.
    #[test]
    fn a_reason_may_be_formatted() {
        const ONE: Entry = Entry {
            dll: "user32",
            name: "F",
            args: &[(Kind::U32, "u")],
            fails: Fails::Value(0),
        };
        assert_eq!(
            line(
                &ONE,
                format_args!("the {} control class is not yet implemented", "Edit"),
                &[1],
                &ALL
            ),
            "stub user32.F(u=0x1): the Edit control class is not yet implemented"
        );
    }

    /// Each key is first once; a full set answers no new key first.
    #[test]
    fn each_case_logs_once() {
        let logged = Logged::<2>::new();
        assert!(logged.first(0x0112));
        assert!(!logged.first(0x0112));
        assert!(logged.first(0));
        assert!(!logged.first(0));
        assert!(!logged.first(7), "the set is full");
        assert!(!logged.first(0x0112));
        let one = Logged::<1>::new();
        assert!(one.first(5));
        assert!(!one.first(5));
    }

    #[test]
    fn the_line_keeps_room_for_its_end() {
        let mut out = Line::new();
        write!(out, "{}", "x".repeat(LINE_BYTES * 2)).unwrap();
        let bytes = out.terminated();
        assert_eq!(bytes.len(), LINE_BYTES);
        assert!(bytes.ends_with(b"...\n\0"));
        let mut short = Line::new();
        short.write_str("stub").unwrap();
        assert_eq!(short.text(), "stub");
        assert_eq!(short.terminated(), b"stub\n\0");
    }

    /// DbgPrint's text is the line as written, with no line end of its own: a stub's line, which
    /// carries its LF, reaches the kernel with that one LF only.
    #[test]
    fn the_shown_text_adds_no_line_end() {
        let mut line = Line::new();
        line.write_str("stub kernel32.X(): not yet implemented\n")
            .unwrap();
        assert_eq!(line.shown(), b"stub kernel32.X(): not yet implemented\n");
        let mut long = Line::new();
        write!(long, "{}", "x".repeat(LINE_BYTES * 2)).unwrap();
        let shown = long.shown();
        assert_eq!(shown.len(), LINE_BYTES - 2);
        assert!(shown.ends_with(b"x..."));
        assert!(long.terminated().ends_with(b"x...\n\0"));
    }
}
