//! Formatted input: scanf's family over a string or a stream, the character read ahead and not
//! taken pushed back into the stream.

use rtl::cstr::bytes_until_nul;

use super::buffer::get;
use super::chars::{get_wide, unget, unget_wide};
use super::table::{stream_at, with_stream};
use super::{EOF, IOSTRG};
use crate::data::File;
use crate::edge;
use crate::format::{Args, Unit};
use crate::lowio;
use crate::scan::{self, Units};

/// swscanf's body: the wide string scanned ([`scan::scan`]).
///
/// # Safety
///
/// `input` and `text` are NUL-terminated; `args` holds the pointers its fields store through.
pub unsafe extern "C" fn swscanf_va(input: *const u16, text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::wide_format(text, args) };
    // SAFETY: as above.
    scan::scan(
        &mut Units::new(unsafe { edge::wide(input) }),
        text,
        &mut args,
    )
}

/// sscanf's body: the narrow string scanned ([`scan::scan`]).
///
/// # Safety
///
/// As swscanf_va's, in bytes.
pub unsafe extern "C" fn sscanf_va(input: *const u8, text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::narrow_format(text, args) };
    // SAFETY: as above.
    scan::scan(
        &mut Units::new(unsafe { bytes_until_nul(input) }),
        text,
        &mut args,
    )
}

/// A stream a scan reads (fscanf's and fwscanf's), under its lock: its bytes (`wide` none), or its
/// wide characters as [`get_wide`] reads them in the descriptor's mode (`wide` whether it is text).
/// The character read ahead and not taken goes back into the stream when the scan ends
/// ([`StreamInput::finish`]), as VC6's input.c ungets it: the next read starts there.
struct StreamInput<'a> {
    file: &'a mut File,
    wide: Option<bool>,
    /// The character read ahead, none at the end; none read yet.
    ahead: Option<Option<u16>>,
}

impl scan::Source for StreamInput<'_> {
    fn peek(&mut self) -> Option<u16> {
        if self.ahead.is_none() {
            let unit = match self.wide {
                None => match get(self.file) {
                    EOF => None,
                    c => Some(c as u16),
                },
                Some(text) => get_wide(self.file, text),
            };
            self.ahead = Some(unit);
        }
        self.ahead.flatten()
    }

    fn take(&mut self) {
        self.ahead = None;
    }
}

impl StreamInput<'_> {
    /// The scan's end: the character read ahead and not taken pushed back ([`unget`]).
    fn finish(self) {
        if let Some(Some(unit)) = self.ahead {
            match self.wide {
                None => unget(&[unit as u8], self.file),
                Some(text) => unget_wide(unit, self.file, text),
            };
        }
    }
}

/// The stream scanned against the format ([`scan::scan`], a format of `U`'s width reading the
/// stream's characters of that width), under its lock; EOF for a null stream.
///
/// # Safety
///
/// `stream` is null or a stream; `args` holds the pointers the format's fields store through.
unsafe fn scan_stream<U: Unit>(stream: *mut File, format: &[U], args: &mut impl Args) -> i32 {
    if stream.is_null() {
        return EOF;
    }
    let body = |s: &mut File, _| {
        let wide = U::WIDE.then(|| s.flag & IOSTRG == 0 && lowio::is_text(s.file));
        let mut input = StreamInput {
            file: s,
            wide,
            ahead: None,
        };
        let count = scan::scan(&mut input, format, args);
        input.finish();
        count
    };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, body) }
}

/// fscanf's body: the stream's bytes scanned.
///
/// # Safety
///
/// `stream` is null or a stream; `text` is NUL-terminated; `args` holds the pointers its fields
/// store through.
pub unsafe extern "C" fn fscanf_va(stream: *mut File, text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::narrow_format(text, args) };
    // SAFETY: as above.
    unsafe { scan_stream(stream, text, &mut args) }
}

/// scanf's body: stdin's bytes scanned.
///
/// # Safety
///
/// As fscanf_va's.
pub unsafe extern "C" fn scanf_va(text: *const u8, args: *const u8) -> i32 {
    // SAFETY: the caller's contract; stdin is `_iob[0]`.
    unsafe { fscanf_va(stream_at(0), text, args) }
}

/// fwscanf's body: the stream's wide characters scanned.
///
/// # Safety
///
/// As fscanf_va's, the format wide.
pub unsafe extern "C" fn fwscanf_va(stream: *mut File, text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract.
    let (text, mut args) = unsafe { edge::wide_format(text, args) };
    // SAFETY: as above.
    unsafe { scan_stream(stream, text, &mut args) }
}

/// wscanf's body: stdin's wide characters scanned.
///
/// # Safety
///
/// As fwscanf_va's.
pub unsafe extern "C" fn wscanf_va(text: *const u16, args: *const u8) -> i32 {
    // SAFETY: the caller's contract; stdin is `_iob[0]`.
    unsafe { fwscanf_va(stream_at(0), text, args) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdio::buffer::tests::reading;

    /// The pointers a scan's fields store through, as a `va_list` (laid out as the host's).
    fn pointers(list: &[usize]) -> Vec<u8> {
        list.iter().flat_map(|p| p.to_ne_bytes()).collect()
    }

    /// fscanf reads the stream's bytes through its buffer, and the character it reads ahead and
    /// does not take goes back for the next read: the newline after a word, the letter after a
    /// number. At the end, before any conversion, EOF; a null stream is EOF too.
    #[test]
    fn fscanf_leaves_the_character_it_did_not_take() {
        let mut text = *b"12 ab\n7x";
        let mut file = reading(&mut text);
        let stream = core::ptr::addr_of_mut!(file);
        let (mut n, mut word) = (0i32, [0u8; 8]);
        let args = pointers(&[&mut n as *mut i32 as usize, word.as_mut_ptr() as usize]);
        // SAFETY: the test's stream; the list holds the pointers the formats store through.
        unsafe {
            assert_eq!(fscanf_va(stream, b"%d %s\0".as_ptr(), args.as_ptr()), 2);
            assert_eq!((n, &word[..3]), (12, &b"ab\0"[..]));
            assert_eq!((*stream).ptr.read(), b'\n', "the newline is the next byte");
            assert_eq!(fscanf_va(stream, b"%d\0".as_ptr(), args.as_ptr()), 1);
            assert_eq!(n, 7);
            assert_eq!(get(&mut *stream), b'x' as i32);
            // The buffer is spent and the refill fails: the end, before any conversion.
            assert_eq!(fscanf_va(stream, b"%d\0".as_ptr(), args.as_ptr()), EOF);
            assert_eq!(n, 7);
            assert_eq!(
                fscanf_va(core::ptr::null_mut(), b"%d\0".as_ptr(), args.as_ptr()),
                EOF
            );
        }
    }

    /// fwscanf reads the stream's wide characters as fgetws does (a descriptor not open in text
    /// mode: two bytes each), its `%c` a wide character; a wide scan at the end answers 0.
    #[test]
    fn fwscanf_reads_wide_characters() {
        use rtl::testing::wide_z;
        let mut binary = *b"1\0 \0z\0";
        let mut file = reading(&mut binary);
        let stream = core::ptr::addr_of_mut!(file);
        let (mut n, mut c) = (0i32, [0u16; 2]);
        let args = pointers(&[&mut n as *mut i32 as usize, c.as_mut_ptr() as usize]);
        // SAFETY: the test's stream; the list holds the pointers the formats store through.
        unsafe {
            assert_eq!(
                fwscanf_va(stream, wide_z("%d %c").as_ptr(), args.as_ptr()),
                2
            );
            assert_eq!((n, c[0]), (1, b'z' as u16));
            assert_eq!(fwscanf_va(stream, wide_z("%d").as_ptr(), args.as_ptr()), 0);
        }
    }
}
