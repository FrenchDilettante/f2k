//! Character and line I/O: fgets and fputs, their wide forms fgetws and fputws, and the
//! characters ungetc and ungetwc push back.

use rtl::cstr::bytes_until_nul;

use super::buffer::{get, give_buffer, put};
use super::print::{output, wide_output, Stream, WideStream};
use super::table::{stream_at, with_stream};
use super::{BUFFERED, EOF, IOEOF, IOREAD, IORW, IOSTRG, IOWRT};
use crate::ctype;
use crate::data::File;
use crate::edge::{self, WideUnit};
use crate::format::Output;
use crate::lowio;
use crate::thread::{set_errno, EILSEQ};

/// fgets: a line (its newline kept), at most `n - 1` bytes, NUL-terminated into `buffer`; NULL at
/// the end before any byte, or on an error. The stream's lock is held across its reads.
///
/// # Safety
///
/// `buffer` holds `n` bytes; `stream` is a stream.
#[unsafe(export_name = "f2k_export_fgets")]
pub unsafe extern "C" fn fgets(buffer: *mut u8, n: i32, stream: *mut File) -> *mut u8 {
    if n <= 0 || stream.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: the caller's buffer of `n` bytes.
    let out = unsafe { core::slice::from_raw_parts_mut(buffer, n as usize) };
    let body = |s: &mut File, _| {
        let mut length = 0usize;
        while length + 1 < out.len() {
            let c = get(s);
            if c == EOF {
                if length == 0 {
                    return false;
                }
                break;
            }
            out[length] = c as u8;
            length += 1;
            if c == b'\n' as i32 {
                break;
            }
        }
        out[length] = 0;
        true
    };
    // SAFETY: the caller's stream.
    if unsafe { with_stream(stream, body) } {
        buffer
    } else {
        core::ptr::null_mut()
    }
}

/// fputs: the string written to the stream (stdout or stderr on a device through a buffer lent
/// for the call, as printf's output); 0, or EOF when a write failed.
///
/// # Safety
///
/// `text` is NUL-terminated; `stream` is a stream.
#[unsafe(export_name = "f2k_export_fputs")]
pub unsafe extern "C" fn fputs(text: *const u8, stream: *mut File) -> i32 {
    let emit = |out: &mut Stream| {
        // SAFETY: the caller's string, read under the stream's lock.
        for &byte in unsafe { bytes_until_nul(text) } {
            out.put(u32::from(byte));
        }
        0
    };
    // SAFETY: the caller's stream.
    if unsafe { output(stream, emit) } < 0 {
        EOF
    } else {
        0
    }
}

/// fputws: the wide string written to the stream as wprintf writes each character
/// ([`WideStream`]): in text mode in the LC_CTYPE locale's code page, in binary mode as its two
/// bytes. 0, or -1 (EOF, not the WEOF MSDN names: Windows 2000's capture answers -1): errno EILSEQ
/// for a character the code page lacks (the ones before it written), or a write that failed.
///
/// # Safety
///
/// `text` is NUL-terminated; `stream` is a stream.
#[unsafe(export_name = "f2k_export_fputws")]
pub unsafe extern "C" fn fputws(text: *const u16, stream: *mut File) -> i32 {
    // SAFETY: the caller's string.
    let units = unsafe { edge::wide(text) };
    let emit = |wide: &mut WideStream| {
        for &unit in units {
            wide.put(u32::from(unit.get()));
            if wide.unconverted {
                break;
            }
        }
        0
    };
    // SAFETY: the caller's stream.
    if unsafe { wide_output(stream, emit) } < 0 {
        -1
    } else {
        0
    }
}

/// fgetc: the stream's next character, as an unsigned char; EOF at its end or on an error. The
/// stream's lock is held across the read.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_fgetc")]
pub unsafe extern "C" fn fgetc(stream: *mut File) -> i32 {
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| get(s)) }
}

/// getc: the stream's next character, as fgetc reads it.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_getc")]
pub unsafe extern "C" fn getc(stream: *mut File) -> i32 {
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| get(s)) }
}

/// getchar: stdin's next character, as fgetc reads it.
#[unsafe(export_name = "f2k_export_getchar")]
pub extern "C" fn getchar() -> i32 {
    // SAFETY: stdin is `_iob[0]`.
    unsafe { with_stream(stream_at(0), |s, _| get(s)) }
}

/// fputc: `c` (as an unsigned char) written to the stream; it, or EOF on an error. The stream's
/// lock is held across the write.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_fputc")]
pub unsafe extern "C" fn fputc(c: i32, stream: *mut File) -> i32 {
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| put(c as u8, s)) }
}

/// putc: `c` written to the stream, as fputc writes it.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_putc")]
pub unsafe extern "C" fn putc(c: i32, stream: *mut File) -> i32 {
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| put(c as u8, s)) }
}

/// putchar: `c` written to stdout, as fputc writes it.
#[unsafe(export_name = "f2k_export_putchar")]
pub extern "C" fn putchar(c: i32) -> i32 {
    // SAFETY: stdout is `_iob[1]`.
    unsafe { with_stream(stream_at(1), |s, _| put(c as u8, s)) }
}

/// A wide character read from the stream: in text mode a byte, as mbtowc reads it in the LC_CTYPE
/// locale's code page; in binary mode two bytes, low first. None at the end (a lone last byte in
/// binary mode is no character) or on an error.
pub(super) fn get_wide(s: &mut File, text: bool) -> Option<u16> {
    let low = get(s);
    if low == EOF {
        return None;
    }
    if text {
        return Some(ctype::byte_to_wide(low as u8));
    }
    let high = get(s);
    if high == EOF {
        return None;
    }
    Some(u16::from_le_bytes([low as u8, high as u8]))
}

/// A wide character written to the stream as [`get_wide`] reads it back: in text mode its byte in
/// the LC_CTYPE locale's code page (one the page lacks: errno EILSEQ, nothing written), in binary
/// mode its two bytes, low first. Whether it went out.
pub(super) fn put_wide(c: u16, s: &mut File, text: bool) -> bool {
    if text {
        match ctype::wide_to_byte(c) {
            Some(byte) => put(byte, s) != EOF,
            None => {
                set_errno(EILSEQ);
                false
            }
        }
    } else {
        let bytes = c.to_le_bytes();
        put(bytes[0], s) != EOF && put(bytes[1], s) != EOF
    }
}

/// fgetwc: the stream's next wide character, as [`get_wide`] reads it; WEOF at its end or on an
/// error. The stream's lock is held across the read.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_fgetwc")]
pub unsafe extern "C" fn fgetwc(stream: *mut File) -> u32 {
    let body = |s: &mut File, _| {
        let text = lowio::is_text(s.file);
        get_wide(s, text).map_or(u32::from(ctype::WEOF), u32::from)
    };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, body) }
}

/// getwchar: stdin's next wide character, as fgetwc reads it.
#[unsafe(export_name = "f2k_export_getwchar")]
pub extern "C" fn getwchar() -> u32 {
    // SAFETY: stdin is `_iob[0]`.
    unsafe {
        with_stream(stream_at(0), |s, _| {
            let text = lowio::is_text(s.file);
            get_wide(s, text).map_or(u32::from(ctype::WEOF), u32::from)
        })
    }
}

/// fputwc: the wide character `c` written to the stream as the descriptor's mode takes it
/// ([`put_wide`]); it, or WEOF when the text mode's code page has no character for it (errno
/// EILSEQ) or a write failed. The stream's lock is held across the write.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_fputwc")]
pub unsafe extern "C" fn fputwc(c: u32, stream: *mut File) -> u32 {
    let c = c as u16;
    let body = |s: &mut File, _| {
        let text = lowio::is_text(s.file);
        if put_wide(c, s, text) {
            u32::from(c)
        } else {
            u32::from(ctype::WEOF)
        }
    };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, body) }
}

/// putwchar: the wide character `c` written to stdout, as fputwc writes it.
#[unsafe(export_name = "f2k_export_putwchar")]
pub extern "C" fn putwchar(c: u32) -> u32 {
    let c = c as u16;
    // SAFETY: stdout is `_iob[1]`.
    unsafe {
        with_stream(stream_at(1), |s, _| {
            let text = lowio::is_text(s.file);
            if put_wide(c, s, text) {
                u32::from(c)
            } else {
                u32::from(ctype::WEOF)
            }
        })
    }
}

/// `bytes` pushed back into the stream, the first of them the next byte read (VC6's
/// `_ungetc_lk`, and `_ungetwc_lk`'s two bytes): only a stream reading, or a `+` stream that is not
/// writing, takes them, a buffer given first when it has none yet. They go just before `_ptr`,
/// `_cnt` counting them, and the end of the file is cleared. At the buffer's start, a stream
/// holding nothing makes room for them: the one character MSDN guarantees ungetc; one holding
/// something there, a character already pushed back, has no room (false). Characters read from
/// the buffer leave room for as many pushed back.
pub(super) fn unget(bytes: &[u8], s: &mut File) -> bool {
    if s.flag & IOREAD == 0 && (s.flag & IORW == 0 || s.flag & IOWRT != 0) {
        return false;
    }
    if s.flag & BUFFERED == 0 {
        give_buffer(s);
    }
    let size = bytes.len();
    if (s.ptr as usize).wrapping_sub(s.base as usize) < size {
        if s.cnt != 0 {
            return false;
        }
        // Nothing buffered: the buffer's first bytes are free (its size is two at least).
        s.ptr = s.base.wrapping_add(size);
    }
    s.ptr = s.ptr.wrapping_sub(size);
    // SAFETY: a `FILE` the C runtime keeps (see `with_stream`): the `size` bytes before the old
    // `_ptr` are inside its buffer, above `_base`, and the stream's lock keeps them the call's.
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), s.ptr, size) };
    s.cnt += size as i32;
    s.flag &= !IOEOF;
    s.flag |= IOREAD;
    true
}

/// A wide character pushed back into the stream (VC6's `_ungetwc_lk`), as [`get_wide`] reads it
/// back: in text mode its byte in the LC_CTYPE locale's code page, as wctomb converts it (one it
/// lacks is refused, errno EILSEQ); in binary mode its two bytes, low first.
pub(super) fn unget_wide(c: u16, s: &mut File, text: bool) -> bool {
    if text {
        match ctype::wide_to_byte(c) {
            Some(byte) => unget(&[byte], s),
            None => {
                set_errno(EILSEQ);
                false
            }
        }
    } else {
        unget(&c.to_le_bytes(), s)
    }
}

/// ungetc: `c` (as an unsigned char) pushed back into the stream, the next character read
/// ([`unget`]); answers it, or EOF when `c` is EOF or the stream takes nothing.
///
/// # Safety
///
/// `stream` is null or a stream.
#[unsafe(export_name = "f2k_export_ungetc")]
pub unsafe extern "C" fn ungetc(c: i32, stream: *mut File) -> i32 {
    if c == EOF || stream.is_null() {
        return EOF;
    }
    let body = |s: &mut File, _| {
        if unget(&[c as u8], s) {
            c & 0xFF
        } else {
            EOF
        }
    };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, body) }
}

/// ungetwc: the wide character `c` pushed back into the stream ([`unget_wide`], as the
/// descriptor's mode takes it); answers it, or WEOF when `c` is WEOF or the stream takes nothing.
///
/// # Safety
///
/// `stream` is null or a stream.
#[unsafe(export_name = "f2k_export_ungetwc")]
pub unsafe extern "C" fn ungetwc(c: u32, stream: *mut File) -> u32 {
    let c = c as u16;
    if c == ctype::WEOF || stream.is_null() {
        return ctype::WEOF.into();
    }
    let body = |s: &mut File, _| {
        let text = s.flag & IOSTRG == 0 && lowio::is_text(s.file);
        if unget_wide(c, s, text) {
            c.into()
        } else {
            ctype::WEOF.into()
        }
    };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, body) }
}

/// fgetws: a line of wide characters (its newline kept), at most `n - 1` of them, NUL-terminated
/// into `buffer` ([`get_wide`] reads each); NULL at the end before any character, or on an error.
///
/// # Safety
///
/// `buffer` holds `n` wide characters; `stream` is a stream.
#[unsafe(export_name = "f2k_export_fgetws")]
pub unsafe extern "C" fn fgetws(buffer: *mut u16, n: i32, stream: *mut File) -> *mut u16 {
    if n <= 0 || stream.is_null() {
        return core::ptr::null_mut();
    }
    // SAFETY: the caller's buffer of `n` wide characters.
    let out = unsafe { edge::wide_parts_mut(buffer, n as usize) };
    let body = |s: &mut File, _| {
        let text = lowio::is_text(s.file);
        let mut length = 0usize;
        while length + 1 < out.len() {
            let Some(c) = get_wide(s, text) else {
                if length == 0 {
                    return false;
                }
                break;
            };
            out[length] = WideUnit::new(c);
            length += 1;
            if c == u16::from(b'\n') {
                break;
            }
        }
        out[length] = WideUnit::new(0);
        true
    };
    // SAFETY: the caller's stream.
    if unsafe { with_stream(stream, body) } {
        buffer
    } else {
        core::ptr::null_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdio::buffer::free_buffer;
    use crate::stdio::buffer::pending;
    use crate::stdio::buffer::tests::{reading, writing};
    use crate::stdio::table::with_iob;
    use crate::stdio::{IOERR, IOMYBUF, IOYOURBUF};

    /// ungetc's one character: a stream that has read nothing takes one (a buffer given first),
    /// read back next, and refuses a second at the buffer's start; one that has read from its
    /// buffer takes as many as it read, last pushed first read. EOF itself, and a stream writing,
    /// take nothing. The end of the file is cleared.
    #[test]
    fn ungetc_pushes_back_one_character_at_least() {
        let mut file = File {
            flag: IOREAD | IOEOF,
            file: 2000,
            ..File::UNUSED
        };
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe {
            assert_eq!(ungetc(EOF, stream), EOF);
            assert_eq!(ungetc(0x141, stream), 0x41);
            assert_eq!((*stream).flag & (IOEOF | IOMYBUF), IOMYBUF);
            assert_eq!(ungetc(b'z' as i32, stream), EOF, "a second at the start");
            assert_eq!(get(&mut *stream), b'A' as i32);
            assert_eq!((*stream).cnt, 0);
            free_buffer(&mut *stream);
        }

        let mut text = *b"abcd";
        let mut file = reading(&mut text);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream and buffer.
        unsafe {
            assert_eq!(get(&mut *stream), b'a' as i32);
            assert_eq!(get(&mut *stream), b'b' as i32);
            assert_eq!(ungetc(b'x' as i32, stream), b'x' as i32);
            assert_eq!(ungetc(b'y' as i32, stream), b'y' as i32);
            assert_eq!(
                ungetc(b'q' as i32, stream),
                EOF,
                "no room before the buffer"
            );
            let read: Vec<i32> = (0..4).map(|_| get(&mut *stream)).collect();
            assert_eq!(read, [b'y', b'x', b'c', b'd'].map(i32::from));
        }

        let mut buffer = [0u8; 8];
        let mut file = writing(&mut buffer);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe { assert_eq!(ungetc(b'x' as i32, stream), EOF, "a stream writing") };
        // SAFETY: a null stream.
        unsafe { assert_eq!(ungetc(b'x' as i32, core::ptr::null_mut()), EOF) };
    }

    /// A `+` stream that is neither reading nor writing yet takes a character back, and reads.
    #[test]
    fn ungetc_starts_a_plus_stream_reading() {
        let mut buffer = [0u8; 4];
        let mut file = File {
            flag: IORW | IOYOURBUF,
            cnt: 0,
            ..reading(&mut buffer)
        };
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe {
            assert_eq!(ungetc(b'k' as i32, stream), b'k' as i32);
            assert_eq!((*stream).flag & (IOREAD | IOWRT), IOREAD);
            assert_eq!(get(&mut *stream), b'k' as i32);
        }
    }

    /// ungetwc pushes back what get_wide reads: in text mode a byte, as the "C" locale's code page
    /// has the character (one it lacks refused, errno EILSEQ); in binary mode two bytes, low
    /// first. WEOF is refused.
    #[test]
    fn ungetwc_pushes_back_as_the_mode_reads() {
        let _locale = ctype::tests::LOCALE.lock().unwrap();
        // SAFETY: setlocale over a NUL-terminated name.
        unsafe { ctype::setlocale(0, b"C\0".as_ptr()) };
        let mut text = *b"ab";
        let mut file = reading(&mut text);
        assert_eq!(get_wide(&mut file, true), Some(0x61));
        assert!(unget_wide(0xE9, &mut file, true));
        assert_eq!(get_wide(&mut file, true), Some(0xE9));
        set_errno(0);
        assert!(!unget_wide(0x3B1, &mut file, true));
        assert_eq!(crate::thread::errno(), EILSEQ);
        assert_eq!(get_wide(&mut file, true), Some(0x62));

        let mut binary = *b"a\0b\0";
        let mut file = reading(&mut binary);
        assert_eq!(get_wide(&mut file, false), Some(0x61));
        assert!(unget_wide(0x3B1, &mut file, false));
        assert!(!unget_wide(0x41, &mut file, false), "no room for two more");
        assert_eq!(get_wide(&mut file, false), Some(0x3B1));
        assert_eq!(get_wide(&mut file, false), Some(0x62));

        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe { assert_eq!(ungetwc(0xFFFF, stream), 0xFFFF) };
    }

    /// fgetws's characters: in text mode one byte each, as mbtowc reads it in the "C" locale; in
    /// binary mode two bytes each, low first, a lone last byte no character.
    #[test]
    fn wide_characters_are_read_as_the_mode_says() {
        let _locale = ctype::tests::LOCALE.lock().unwrap();
        // SAFETY: setlocale over a NUL-terminated name.
        unsafe { ctype::setlocale(0, b"C\0".as_ptr()) };
        let mut text = *b"a\xE9\n";
        let mut file = reading(&mut text);
        let read: Vec<u16> = (0..3).filter_map(|_| get_wide(&mut file, true)).collect();
        assert_eq!(read, [0x61, 0xE9, 0x0A]);
        let mut binary = *b"a\0\xB1\x03b";
        let mut file = reading(&mut binary);
        assert_eq!(get_wide(&mut file, false), Some(0x61));
        assert_eq!(get_wide(&mut file, false), Some(0x3B1));
        assert_eq!(get_wide(&mut file, false), None);
    }

    /// fgetc and getc read the stream's bytes in order, each answered as an unsigned char, and EOF
    /// (-1) once the buffer is empty and the refill fails.
    #[test]
    fn fgetc_and_getc_read_bytes_then_eof() {
        let mut text = *b"ab\ncd";
        let mut file = reading(&mut text);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe {
            assert_eq!(fgetc(stream), 0x61);
            assert_eq!(getc(stream), 0x62);
            assert_eq!(fgetc(stream), b'\n' as i32);
            assert_eq!(getc(stream), b'c' as i32);
            assert_eq!(fgetc(stream), b'd' as i32);
            assert_eq!(fgetc(stream), EOF);
            assert_eq!((*stream).flag & IOERR, IOERR);
        }
    }

    /// fputc and putc store the character in the stream's buffer and answer it as an unsigned
    /// char; a stream that cannot write answers EOF.
    #[test]
    fn fputc_and_putc_write_the_character_and_answer_it() {
        let mut buffer = [0u8; 8];
        let mut file = writing(&mut buffer);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe {
            assert_eq!(fputc('x' as i32, stream), 120);
            assert_eq!(putc('y' as i32, stream), 121);
            assert_eq!(fputc(0x141, stream), 0x41);
            assert_eq!(pending(&*stream).1, b"xyA");
        }
        let mut file = File {
            flag: IOREAD,
            file: 2000,
            ..File::UNUSED
        };
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe {
            assert_eq!(fputc('x' as i32, stream), EOF);
            assert_eq!((*stream).flag & IOERR, IOERR)
        };
    }

    /// fgetwc reads the stream's wide characters as the descriptor's mode takes them and answers
    /// WEOF (0xFFFF) at the end; the test descriptor is not open, so the mode is binary: two
    /// bytes each, low first.
    #[test]
    fn fgetwc_reads_wide_characters_then_weof() {
        let mut binary = *b"a\0b\0";
        let mut file = reading(&mut binary);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe {
            assert_eq!(fgetwc(stream), 0x0061);
            assert_eq!(fgetwc(stream), 0x0062);
            assert_eq!(fgetwc(stream), u32::from(ctype::WEOF));
        }
    }

    /// fputwc stores the wide character as the descriptor's mode takes it and answers it; binary
    /// mode (the test descriptor's): two bytes, low first.
    #[test]
    fn fputwc_writes_the_wide_character_and_answers_it() {
        let mut buffer = [0u8; 8];
        let mut file = writing(&mut buffer);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe {
            assert_eq!(fputwc(0x3B1, stream), 0x3B1);
            assert_eq!(pending(&*stream).1, &[0xB1, 0x03]);
        }
    }

    /// In text mode a wide character goes out as its byte in the LC_CTYPE locale's code page
    /// when the page has it, and is refused with errno EILSEQ when it has not (the capture's 233
    /// for U+00E9, WEOF for U+03B1).
    #[test]
    fn put_wide_in_text_mode_uses_the_locales_code_page() {
        let _locale = ctype::tests::LOCALE.lock().unwrap();
        // SAFETY: setlocale over a NUL-terminated name.
        unsafe { ctype::setlocale(0, b"C\0".as_ptr()) };
        let mut buffer = [0u8; 8];
        let mut file = writing(&mut buffer);
        set_errno(0);
        assert!(put_wide(0x00E9, &mut file, true));
        assert!(!put_wide(0x03B1, &mut file, true));
        assert_eq!(crate::thread::errno(), EILSEQ);
        assert_eq!(pending(&file).1, &[0xE9]);
    }

    /// getchar and getwchar read stdin (`_iob[0]`), putchar and putwchar write stdout
    /// (`_iob[1]`), each as the matching f* call over that stream (the test descriptors are not
    /// open, so the wide forms take binary mode).
    #[test]
    fn the_short_forms_use_the_standard_streams() {
        let _iob = crate::data::IOB_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        crate::data::open_standard_streams();
        let mut input = *b"Z\xB1\x03";
        with_iob(0, |s, _| {
            *s = File {
                flag: IOREAD | IOYOURBUF,
                file: 2000,
                ..reading(&mut input)
            };
        });
        let mut buffer = [0u8; 8];
        with_iob(1, |s, _| {
            *s = File {
                flag: IOWRT | IOYOURBUF,
                file: 2000,
                ..writing(&mut buffer)
            };
        });
        // The process's standard streams, under the IOB_TESTS lock.
        assert_eq!(getchar(), 0x5A);
        assert_eq!(getwchar(), 0x03B1);
        assert_eq!(putchar('P' as i32), 80);
        assert_eq!(putwchar(u32::from(b'a')), 97);
        with_iob(1, |s, _| assert_eq!(pending(s).1, b"P\x61\0"));
    }
}
