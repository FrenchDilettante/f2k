//! The text a native program handles without an allocator: UTF-16 strings built in a buffer of
//! fixed room ([`WideBuf`]), shown through `core::fmt` ([`Wide`]), a debugger line formatted into a
//! NUL-terminated buffer ([`Line`]), and an environment block's variables looked up ([`variable`]).
//! Host-tested; the calls that hand them to ntdll are `sys`'s.

use core::fmt;

/// UTF-16 units shown as text (an unpaired surrogate as U+FFFD).
#[derive(Clone, Copy)]
pub struct Wide<'a>(pub &'a [u16]);

impl fmt::Display for Wide<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in char::decode_utf16(self.0.iter().copied()) {
            fmt::Write::write_char(f, c.unwrap_or(char::REPLACEMENT_CHARACTER))?;
        }
        Ok(())
    }
}

/// A UTF-16 string of at most `N` units, built in place: the units a counted string borrows.
#[derive(Clone, Copy)]
pub struct WideBuf<const N: usize> {
    units: [u16; N],
    len: usize,
}

/// The room's end: what [`WideBuf`] refuses past its `N` units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

impl<const N: usize> Default for WideBuf<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> WideBuf<N> {
    /// An empty string.
    pub const fn new() -> Self {
        Self {
            units: [0; N],
            len: 0,
        }
    }

    /// The string `text` (ASCII or not) makes, or [`Full`].
    pub fn of(text: &str) -> Result<Self, Full> {
        let mut string = Self::new();
        string.push_str(text)?;
        Ok(string)
    }

    /// The string of `units`, or [`Full`].
    pub fn from_units(units: &[u16]) -> Result<Self, Full> {
        let mut string = Self::new();
        string.push_units(units)?;
        Ok(string)
    }

    /// `text` appended, or [`Full`] (the string unchanged).
    pub fn push_str(&mut self, text: &str) -> Result<(), Full> {
        if self.len + text.encode_utf16().count() > N {
            return Err(Full);
        }
        for unit in text.encode_utf16() {
            self.units[self.len] = unit;
            self.len += 1;
        }
        Ok(())
    }

    /// `units` appended, or [`Full`] (the string unchanged).
    pub fn push_units(&mut self, units: &[u16]) -> Result<(), Full> {
        let end = self.len + units.len();
        self.units
            .get_mut(self.len..end)
            .ok_or(Full)?
            .copy_from_slice(units);
        self.len = end;
        Ok(())
    }

    /// The units.
    pub fn units(&self) -> &[u16] {
        &self.units[..self.len]
    }
}

/// What `core::fmt` writes, appended; a text past the room is refused whole ([`Full`] as
/// `fmt::Error`), the string as it was.
impl<const N: usize> fmt::Write for WideBuf<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push_str(text).map_err(|Full| fmt::Error)
    }
}

/// The UTF-16LE `bytes` (a registry value's data, a listing's string) as units in `out`: the
/// units, or [`Full`] when `out` has too little room. An odd last byte is dropped.
pub fn units_of<'o>(bytes: &[u8], out: &'o mut [u16]) -> Result<&'o [u16], Full> {
    let (pairs, _) = bytes.as_chunks::<2>();
    let out = out.get_mut(..pairs.len()).ok_or(Full)?;
    for (unit, pair) in out.iter_mut().zip(pairs) {
        *unit = u16::from_le_bytes(*pair);
    }
    Ok(out)
}

/// One debugger line of at most `N - 1` bytes, NUL-terminated: what `core::fmt` writes, cut at the
/// room (on a character's boundary), as DbgPrint's own buffer cuts a long text.
pub struct Line<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Default for Line<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Line<N> {
    /// An empty line.
    pub const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }

    /// The text, its terminator included.
    pub fn terminated(&self) -> &[u8] {
        &self.bytes[..=self.len]
    }

    /// The text, without its terminator.
    pub fn text(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl<const N: usize> fmt::Write for Line<N> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let room = N - 1 - self.len;
        let mut take = text.len().min(room);
        while !text.is_char_boundary(take) {
            take -= 1;
        }
        self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
        self.len += take;
        // A cut line still prints: the rest is dropped, as DbgPrint drops it.
        Ok(())
    }
}

/// The value of the variable `name` (compared without regard to ASCII case, as the environment's
/// names are) in the environment block `block` (`NAME=value` strings, each NUL-terminated, an empty
/// one last); none when unset.
pub fn variable<'b>(block: &'b [u16], name: &str) -> Option<&'b [u16]> {
    block
        .split(|&unit| unit == 0)
        .take_while(|entry| !entry.is_empty())
        .find_map(|entry| {
            // A name starting with '=' (a drive's current directory) keeps its first '='.
            let at = entry
                .iter()
                .skip(1)
                .position(|&unit| unit == u16::from(b'='))?
                + 1;
            let (key, value) = entry.split_at(at);
            let same = key.len() == name.len()
                && key.iter().zip(name.bytes()).all(|(&unit, byte)| {
                    u8::try_from(unit).is_ok_and(|unit| unit.eq_ignore_ascii_case(&byte))
                });
            same.then_some(&value[1..])
        })
}

#[cfg(test)]
mod tests {
    use core::fmt::Write;

    use super::*;

    fn units(text: &str) -> std::vec::Vec<u16> {
        text.encode_utf16().collect()
    }

    /// A string grows to its room and no further; a refused push leaves it as it was.
    #[test]
    fn a_wide_string_holds_its_room() {
        let mut string = WideBuf::<8>::of("\\??\\C:").unwrap();
        assert_eq!(string.units(), units("\\??\\C:").as_slice());
        assert_eq!(string.push_str("\\abc"), Err(Full));
        assert_eq!(string.push_units(&units("\\a")), Ok(()));
        assert_eq!(string.push_units(&units("b")), Err(Full));
        assert_eq!(string.units(), units("\\??\\C:\\a").as_slice());
        assert_eq!(std::format!("{}", Wide(string.units())), "\\??\\C:\\a");
    }

    /// `core::fmt` writes into a wide string up to its room; bytes become units, pair by pair.
    #[test]
    fn wide_strings_take_formatting_and_bytes() {
        let mut string = WideBuf::<6>::new();
        write!(string, "{:04x}", 0x803).unwrap();
        assert!(write!(string, "abc").is_err());
        assert_eq!(string.units(), units("0803").as_slice());
        assert_eq!(WideBuf::<2>::from_units(&units("abc")).err(), Some(Full));
        let mut out = [0u16; 3];
        assert_eq!(units_of(b"C\0:\0x", &mut out), Ok(&units("C:")[..]));
        assert_eq!(units_of(b"a\0b\0c\0d\0", &mut out), Err(Full));
    }

    /// Units show as their text, an unpaired surrogate as the replacement character.
    #[test]
    fn wide_units_show_as_text() {
        assert_eq!(
            std::format!("{}", Wide(&[0x43, 0x3A, 0xD800, 0x5C])),
            "C:\u{FFFD}\\"
        );
    }

    /// A line keeps its room's bytes less the terminator, cut on a character's boundary.
    #[test]
    fn a_line_is_cut_at_its_room() {
        let mut line = Line::<8>::new();
        write!(line, "ab{}", 12).unwrap();
        assert_eq!(line.terminated(), b"ab12\0");
        write!(line, "x\u{E9}yz").unwrap();
        assert_eq!(line.text(), b"ab12x\xC3\xA9");
        write!(line, "more").unwrap();
        assert_eq!(line.terminated(), b"ab12x\xC3\xA9\0");
    }

    /// A variable is found by its name in any case; a drive's `=C:` entry keeps its leading `=`.
    #[test]
    fn variables_are_found_by_name() {
        let block = units("=C:=C:\\\0Path=C:\\WINNT\\system32\0SystemRoot=C:\\WINNT\0\0");
        assert_eq!(
            variable(&block, "SYSTEMROOT"),
            Some(units("C:\\WINNT").as_slice())
        );
        assert_eq!(
            variable(&block, "path"),
            Some(units("C:\\WINNT\\system32").as_slice())
        );
        assert_eq!(variable(&block, "=C:"), Some(units("C:\\").as_slice()));
        assert_eq!(variable(&block, "windir"), None);
        assert_eq!(variable(&units("\0\0"), "Path"), None);
    }
}
