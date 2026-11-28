//! A stream's position: ftell, reckoned as VC6's, fseek, and clearerr.

use super::buffer::{flush, own_buffer, pending};
use super::table::with_stream;
use super::{EOF, IOCTRLZ, IOEOF, IOERR, IOMYBUF, IOREAD, IORW, IOWRT, IOYOURBUF, SMALL_BUFFER};
use crate::data::File;
use crate::lowio;
use crate::thread::{set_errno, EINVAL};

/// The stream's position as ftell answers it ([`file_position`] over its descriptor's): -1 (errno)
/// when the descriptor has no position, or the stream is not open.
fn position(s: &mut File) -> i32 {
    if s.cnt < 0 {
        s.cnt = 0;
    }
    let fd = s.file;
    let at = lowio::seek(fd, 0, SEEK_CUR);
    if at < 0 {
        return -1;
    }
    let text = lowio::is_text(fd);
    let at_end = || {
        let end = lowio::seek(fd, 0, SEEK_END);
        if end != at {
            lowio::seek(fd, at, SEEK_SET);
        }
        end == at
    };
    let after_cr = || lowio::read_after_cr(fd);
    match file_position(s, at, text, at_end, after_cr) {
        Some(position) => position,
        None => {
            set_errno(EINVAL);
            -1
        }
    }
}

/// The stream's position in its file's bytes, its descriptor's being `at`, as VC6's ftell
/// reckons it. Writing, the bytes pending are added, each LF counted as the CR LF it goes out as
/// in `text` mode. Reading, the bytes the last fill took from the file are taken off and those
/// read from the buffer added: in `text` mode, the fill's bytes are its buffer's size (512 after
/// fseek's small fill, one more when `after_cr` says its first LF's CR came before it) unless
/// `at_end` says the descriptor is at the file's end, when they are the bytes it buffered, each
/// LF as CR LF and a Ctrl-Z it stopped at counted — so a text file of bare LFs reads back short
/// (fd's textmode capture: `-2` after its first byte). None for a stream that is not open.
pub(super) fn file_position(
    s: &File,
    at: i32,
    text: bool,
    at_end: impl FnOnce() -> bool,
    after_cr: impl FnOnce() -> bool,
) -> Option<i32> {
    if s.flag & (IOMYBUF | IOYOURBUF) == 0 {
        return Some(at - s.cnt);
    }
    let lines = |bytes: &[u8]| bytes.iter().filter(|&&byte| byte == b'\n').count() as i32;
    let (taken, before) = pending(s);
    let mut offset = taken.max(0);
    if s.flag & (IOWRT | IOREAD) != 0 {
        if text {
            offset += lines(before);
        }
    } else if s.flag & IORW == 0 {
        return None;
    }
    if at == 0 {
        return Some(offset);
    }
    let mut at = at;
    if s.flag & IOREAD != 0 {
        if s.cnt == 0 {
            offset = 0;
        } else {
            let mut filled = s.cnt + taken.max(0);
            if text {
                if at_end() {
                    // SAFETY: a `FILE` the C runtime keeps (see `with_stream`): reading, its
                    // buffer holds the `_cnt` bytes after `_ptr`, and those before it.
                    let held = unsafe { core::slice::from_raw_parts(s.base, filled as usize) };
                    filled += lines(held);
                    if s.flag & IOCTRLZ != 0 {
                        filled += 1;
                    }
                } else {
                    filled = if filled <= SMALL_BUFFER && own_buffer(s) {
                        SMALL_BUFFER
                    } else {
                        s.bufsiz
                    };
                    if after_cr() {
                        filled += 1;
                    }
                }
            }
            at -= filled;
        }
    }
    Some(at + offset)
}

/// ftell: the stream's position, as a count of the file's bytes ([`position`]); -1 (errno) on an
/// error.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_ftell")]
pub unsafe extern "C" fn ftell(stream: *mut File) -> i32 {
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| position(s)) }
}

/// fseek's origins (stdio.h's SEEK_SET, SEEK_CUR and SEEK_END).
const SEEK_SET: u32 = 0;
const SEEK_CUR: u32 = 1;
const SEEK_END: u32 = 2;

/// fseek: the stream moved to `offset` from `origin` (the start, the current position, the end):
/// its pending output written, its buffered input dropped, its end of the file cleared (the
/// descriptor's Ctrl-Z too), and a stream opened for update free to read or write next. 0, or -1:
/// EINVAL for another origin, the descriptor's error for a position it refuses.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_fseek")]
pub unsafe extern "C" fn fseek(stream: *mut File, offset: i32, origin: i32) -> i32 {
    let origin = origin as u32;
    if !matches!(origin, SEEK_SET | SEEK_CUR | SEEK_END) {
        set_errno(EINVAL);
        return -1;
    }
    let body = |s: &mut File, _| {
        s.flag &= !IOEOF;
        let (offset, origin) = if origin == SEEK_CUR {
            let at = position(s);
            if at < 0 {
                return -1;
            }
            (at.wrapping_add(offset), SEEK_SET)
        } else {
            (offset, origin)
        };
        if flush(s) == EOF {
            return -1;
        }
        if s.flag & IORW != 0 {
            s.flag &= !(IOREAD | IOWRT);
        } else if s.flag & IOREAD != 0 && own_buffer(s) {
            s.bufsiz = SMALL_BUFFER;
        }
        if lowio::seek(s.file, offset, origin) < 0 {
            -1
        } else {
            0
        }
    };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, body) }
}

/// clearerr: the stream's end-of-file and error indicators cleared.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_clearerr")]
pub unsafe extern "C" fn clearerr(stream: *mut File) {
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| s.flag &= !(IOEOF | IOERR)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdio::buffer::get;
    use crate::stdio::buffer::tests::reading;
    use crate::stdio::IONBF;

    /// ftell after each byte read of a text file wholly buffered, as fd's textmode capture traces
    /// it: the fill's bytes counted back from the file's end with each LF as CR LF (and the
    /// Ctrl-Z it stopped at), so "ab\r\ncd\r\n" reads 1 2 4 5 6 8, a file of bare LFs reads short
    /// (-2 0 1 3 4 6), and "a\r\nb^Zcd" 3 5 7.
    #[test]
    fn ftell_reckons_a_text_fill_as_vc6_does() {
        let trace = |held: &[u8], at: i32, flag: i32| {
            let mut buffer = held.to_vec();
            let mut file = File {
                flag: IOREAD | IOMYBUF | flag,
                ..reading(&mut buffer)
            };
            (0..held.len())
                .map(|_| {
                    get(&mut file);
                    file_position(&file, at, true, || true, || panic!("at the end")).unwrap()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(trace(b"ab\ncd\n", 8, 0), [1, 2, 4, 5, 6, 8]);
        assert_eq!(trace(b"a\nb\nc\n", 6, 0), [-2, 0, 1, 3, 4, 6]);
        assert_eq!(trace(b"a\nb", 7, IOCTRLZ), [3, 5, 7]);
    }

    /// ftell of a text stream whose fill did not reach the file's end: the fill took its buffer's
    /// size from the file (512 after fseek's small fill), one more when its first LF's CR came
    /// before it; nothing buffered is the descriptor's position; one neither reading nor writing,
    /// nor open for update, is none.
    #[test]
    fn ftell_counts_a_full_fill_as_its_buffer() {
        let mut buffer = [b'x'; 16];
        let mut file = File {
            flag: IOREAD | IOYOURBUF,
            ..reading(&mut buffer)
        };
        get(&mut file);
        assert_eq!(
            file_position(&file, 100, true, || false, || false),
            Some(85)
        );
        assert_eq!(file_position(&file, 100, true, || false, || true), Some(84));
        file.flag = IOREAD | IOMYBUF;
        assert_eq!(
            file_position(&file, 1000, true, || false, || false),
            Some(489)
        );
        file.cnt = 0;
        assert_eq!(
            file_position(&file, 100, true, || false, || false),
            Some(100)
        );
        file.flag = IOMYBUF;
        assert_eq!(file_position(&file, 100, true, || false, || false), None);
        file.flag = IONBF;
        file.cnt = 3;
        assert_eq!(
            file_position(&file, 100, true, || false, || false),
            Some(97)
        );
    }

    /// fseek refuses an origin other than SEEK_SET, SEEK_CUR and SEEK_END (EINVAL), the stream
    /// untouched; one whose descriptor has no position fails.
    #[test]
    fn fseek_checks_its_origin() {
        let mut text = *b"abc";
        let mut file = File {
            flag: IOREAD | IOYOURBUF | IOEOF,
            ..reading(&mut text)
        };
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream.
        unsafe {
            set_errno(0);
            assert_eq!(fseek(stream, 0, 7), -1);
            assert_eq!(crate::thread::errno(), EINVAL);
            assert_eq!(((*stream).cnt, (*stream).flag & IOEOF), (3, IOEOF));
            assert_eq!(fseek(stream, 1, SEEK_CUR as i32), -1);
            assert_eq!((*stream).flag & IOEOF, 0);
        }
    }
}
