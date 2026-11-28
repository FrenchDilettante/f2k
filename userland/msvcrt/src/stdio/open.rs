//! Opening and closing streams: fopen and its mode, _fdopen, fclose, and the streams `_popen`
//! opens and closes over a pipe's end.

use rtl::cstr::bytes_until_nul;

use super::buffer::{flush, free_buffer};
use super::table::{claim, stream_at, with_iob, with_stream};
use super::{EOF, IOREAD, IORW, IOSTRG, IOWRT};
use crate::data::File;
use crate::lowio;
use crate::thread::{set_errno, EBADF, EINVAL};

/// fclose: the stream flushed, its buffer freed, its descriptor closed; 0, or EOF.
///
/// # Safety
///
/// `stream` is a stream.
#[unsafe(export_name = "f2k_export_fclose")]
pub unsafe extern "C" fn fclose(stream: *mut File) -> i32 {
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| close_file(s)) }
}

/// fclose's work, under the stream's lock.
pub(super) fn close_file(s: &mut File) -> i32 {
    if s.flag & IOSTRG != 0 || s.flag & (IOREAD | IOWRT | IORW) == 0 {
        s.flag = 0;
        return EOF;
    }
    let mut result = flush(s);
    free_buffer(s);
    if lowio::close(s.file) < 0 {
        result = EOF;
    }
    if !s.tmpfname.is_null() {
        // SAFETY: a `FILE` the C runtime keeps: its temporary name is a block of the C runtime's
        // heap, forgotten below.
        unsafe { crate::heap::release(s.tmpfname) };
    }
    *s = File::UNUSED;
    result
}

/// `_iob`'s stream `index` closed, as fclose closes it.
pub fn close_at(index: usize) -> i32 {
    with_iob(index, |s, _| close_file(s))
}

/// A stream of `_iob`'s over descriptor `fd`, writing or reading as `writing` says (its
/// translation the descriptor's): its index, or none with EMFILE when none is free.
pub fn open_over(fd: i32, writing: bool) -> Option<usize> {
    claim(if writing { IOWRT } else { IOREAD }, fd)
}

/// _fdopen: a stream over descriptor `fd`, reading (`r`), writing (`w`, `a`) or both (`+`); the
/// translation stays the descriptor's. NULL for a bad mode (EINVAL), a descriptor not open
/// (EBADF), or no free stream (EMFILE). Each stream is looked at, and claimed when free, under its
/// own lock.
///
/// # Safety
///
/// `mode` is NUL-terminated.
#[unsafe(export_name = "f2k_export__fdopen")]
pub unsafe extern "C" fn fdopen(fd: i32, mode: *const u8) -> *mut File {
    // SAFETY: the caller's mode string.
    let mode = unsafe { bytes_until_nul(mode) };
    let mut flag = match mode.first() {
        Some(b'r') => IOREAD,
        Some(b'w' | b'a') => IOWRT,
        _ => {
            set_errno(EINVAL);
            return core::ptr::null_mut();
        }
    };
    if mode[1..].contains(&b'+') {
        flag = IORW;
    }
    if lowio::get_osfhandle(fd) == -1 {
        set_errno(EBADF);
        return core::ptr::null_mut();
    }
    match claim(flag, fd) {
        Some(i) => stream_at(i),
        None => core::ptr::null_mut(),
    }
}

/// fopen's mode as `_open`'s flags and the stream's `_flag` bits, as VC6's `_openfile` reads it:
/// `r` reads an existing file, `w` writes a file it creates or truncates, `a` writes at the end of
/// one it creates when missing; then up to one each of `+` (both reads and writes), `t` or `b`
/// (the translation, else `_fmode`'s), `c` or `n` (the commit mode, which F2K's streams do not
/// keep), `S` or `R` (`_O_SEQUENTIAL`, `_O_RANDOM`), `T` (`_O_SHORT_LIVED`) and `D`
/// (`_O_TEMPORARY`). The reading stops at a letter it does not know or one of a kind it already
/// took, the rest ignored (fd's modes capture: "rzb" and "rtb" read in text mode, "rbt" in
/// binary). None for a mode starting otherwise.
fn open_mode(mode: &[u8]) -> Option<(i32, i32)> {
    let (mut oflag, mut flag) = match mode.first() {
        Some(b'r') => (lowio::O_RDONLY, IOREAD),
        Some(b'w') => (lowio::O_WRONLY | lowio::O_CREAT | lowio::O_TRUNC, IOWRT),
        Some(b'a') => (lowio::O_WRONLY | lowio::O_CREAT | lowio::O_APPEND, IOWRT),
        _ => return None,
    };
    /// `given` added to `oflag` unless a flag of its `kind` is there already: whether it was.
    fn once(oflag: &mut i32, given: i32, kind: i32) -> bool {
        let free = *oflag & kind == 0;
        if free {
            *oflag |= given;
        }
        free
    }
    let (mut commit, mut scan) = (false, false);
    for &letter in &mode[1..] {
        let taken = match letter {
            b'+' => {
                let free = oflag & lowio::O_RDWR == 0;
                if free {
                    oflag = (oflag & !(lowio::O_WRONLY | lowio::O_RDONLY)) | lowio::O_RDWR;
                    flag = IORW;
                }
                free
            }
            b't' => once(&mut oflag, lowio::O_TEXT, lowio::O_TEXT | lowio::O_BINARY),
            b'b' => once(&mut oflag, lowio::O_BINARY, lowio::O_TEXT | lowio::O_BINARY),
            b'T' => once(&mut oflag, lowio::O_SHORT_LIVED, lowio::O_SHORT_LIVED),
            b'D' => once(&mut oflag, lowio::O_TEMPORARY, lowio::O_TEMPORARY),
            b'c' | b'n' => !core::mem::replace(&mut commit, true),
            b'S' | b'R' => {
                let free = !core::mem::replace(&mut scan, true);
                if free {
                    oflag |= if letter == b'S' {
                        lowio::O_SEQUENTIAL
                    } else {
                        lowio::O_RANDOM
                    };
                }
                free
            }
            _ => false,
        };
        if !taken {
            break;
        }
    }
    Some((oflag, flag))
}

/// fopen: the file `name` opened as `mode` says ([`open_mode`]) through `_open` (shared for
/// reading and writing; a created file is read-write), and a stream over its descriptor. NULL for
/// no free stream (EMFILE: checked first, as VC6's fopen takes the stream before it reads the
/// mode), a bad mode (errno untouched: fd's modes capture shows `"q"` and `""` leaving it 0), or
/// `_open`'s failure (its errno).
///
/// # Safety
///
/// `name` and `mode` are NUL-terminated.
#[unsafe(export_name = "f2k_export_fopen")]
pub unsafe extern "C" fn fopen(name: *const u8, mode: *const u8) -> *mut File {
    // The stream first, held with no descriptor while the file opens.
    let Some(i) = claim(IOREAD, -1) else {
        return core::ptr::null_mut();
    };
    // SAFETY: the caller's mode string.
    let mode = unsafe { bytes_until_nul(mode) };
    let fd = match open_mode(mode) {
        Some((oflag, flag)) => {
            // SAFETY: the caller's NUL-terminated name.
            let fd = unsafe { lowio::open_file(name, oflag, lowio::S_IREAD | lowio::S_IWRITE) };
            (fd >= 0).then_some((fd, flag))
        }
        None => None,
    };
    with_iob(i, |s, _| match fd {
        Some((fd, flag)) => {
            s.file = fd;
            s.flag = flag;
        }
        None => *s = File::UNUSED,
    });
    match fd {
        Some(_) => stream_at(i),
        None => core::ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// fopen's mode as VC6 reads it: a first letter `r`, `w` or `a`, then one of each kind at
    /// most, the reading stopping at an unknown letter or a second of a kind (fd's modes capture:
    /// "rzb" and "rtb" text, "rbt" binary, "q" and "" none).
    #[test]
    fn fopen_reads_its_mode_as_vc6_does() {
        use lowio::{O_APPEND, O_BINARY, O_CREAT, O_RDONLY, O_RDWR, O_TEXT, O_TRUNC, O_WRONLY};
        let mode = |text: &[u8]| open_mode(text);
        assert_eq!(mode(b"r"), Some((O_RDONLY, IOREAD)));
        assert_eq!(mode(b"rtb"), Some((O_TEXT, IOREAD)));
        assert_eq!(mode(b"rbt"), Some((O_BINARY, IOREAD)));
        assert_eq!(mode(b"rzb"), Some((O_RDONLY, IOREAD)));
        assert_eq!(mode(b"r+b"), Some((O_RDWR | O_BINARY, IORW)));
        assert_eq!(mode(b"r++b"), Some((O_RDWR, IORW)));
        assert_eq!(
            mode(b"wb+"),
            Some((O_RDWR | O_CREAT | O_TRUNC | O_BINARY, IORW))
        );
        assert_eq!(
            mode(b"a+D"),
            Some((O_RDWR | O_CREAT | O_APPEND | lowio::O_TEMPORARY, IORW))
        );
        assert_eq!(
            mode(b"wTDcS"),
            Some((
                O_WRONLY
                    | O_CREAT
                    | O_TRUNC
                    | lowio::O_SHORT_LIVED
                    | lowio::O_TEMPORARY
                    | lowio::O_SEQUENTIAL,
                IOWRT
            ))
        );
        assert_eq!(mode(b"rcnb"), Some((O_RDONLY, IOREAD)));
        assert_eq!(mode(b"rSRb"), Some((lowio::O_SEQUENTIAL, IOREAD)));
        assert_eq!(mode(b"q"), None);
        assert_eq!(mode(b""), None);
    }
}
