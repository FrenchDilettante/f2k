//! A stream's buffer: given on the first transfer, filled and flushed through the descriptor
//! (`_filbuf`, `_flsbuf`), lent to stdout and stderr for a call, and set by setvbuf; fflush.

use super::table::{flush_all, with_stream};
use super::{
    BUFFERED,
    EOF,
    IOCTRLZ,
    IOEOF,
    IOERR,
    IOFBF,
    IOLBF,
    IOMYBUF,
    IONBF,
    IOREAD,
    IORW,
    IOSETVBUF,
    IOSTRG,
    IOWRT,
    IOYOURBUF,
    SMALL_BUFFER,
    TEMPORARY,
};
use crate::data::{File, STREAM_BUFFER};
use crate::lowio;

/// The stream's buffer given its own `STREAM_BUFFER` bytes, or (out of memory) none at all: its
/// one-character buffer.
pub(super) fn give_buffer(s: &mut File) {
    let buffer = crate::heap::allocate(STREAM_BUFFER, false);
    if buffer.is_null() {
        s.flag |= IONBF;
        s.base = core::ptr::addr_of_mut!(s.charbuf).cast();
        s.bufsiz = 2;
    } else {
        s.flag |= IOMYBUF;
        s.base = buffer;
        s.bufsiz = STREAM_BUFFER as i32;
    }
    s.ptr = s.base;
    s.cnt = 0;
}

/// The bytes the stream's buffer holds before `_ptr` (the output it has pending), as an `i32`
/// count: none when `_ptr` is not past `_base`.
pub(super) fn pending(s: &File) -> (i32, &[u8]) {
    let count = (s.ptr as usize).wrapping_sub(s.base as usize) as i32;
    if count <= 0 {
        return (count, &[]);
    }
    // SAFETY: a `FILE` the C runtime keeps (see `with_stream`): `_base` to `_ptr` is inside its
    // buffer, and the stream's lock keeps it the call's.
    let bytes = unsafe { core::slice::from_raw_parts(s.base, count as usize) };
    (count, bytes)
}

/// The stream's pending output written to its descriptor, its buffer emptied (`_cnt` 0); a
/// reading stream's buffered input dropped. 0, or EOF on a write error (`_IOERR`).
pub(super) fn flush(s: &mut File) -> i32 {
    let mut result = 0;
    if s.flag & (IOREAD | IOWRT) == IOWRT && s.flag & (IOMYBUF | IOYOURBUF) != 0 {
        let (count, bytes) = pending(s);
        if count > 0 {
            if lowio::write(s.file, bytes) == count {
                if s.flag & IORW != 0 {
                    s.flag &= !IOWRT;
                }
            } else {
                s.flag |= IOERR;
                result = EOF;
            }
        }
    }
    s.ptr = s.base;
    s.cnt = 0;
    result
}

/// `c` stored at the stream's `_ptr`, which moves past it.
///
/// # Safety
///
/// `_ptr` is inside the stream's buffer, with room for the byte (`_cnt` counted it).
unsafe fn store(s: &mut File, c: u8) {
    // SAFETY: the caller's contract.
    unsafe { s.ptr.write(c) };
    s.ptr = s.ptr.wrapping_add(1);
}

/// The byte at the stream's `_ptr`, which moves past it.
///
/// # Safety
///
/// `_ptr` is inside the bytes the stream's buffer holds (`_cnt` counted it).
unsafe fn take(s: &mut File) -> u8 {
    // SAFETY: the caller's contract.
    let c = unsafe { s.ptr.read() };
    s.ptr = s.ptr.wrapping_add(1);
    c
}

/// A character written through the stream's buffer when it is full, or has none yet (MSVC's
/// `_flsbuf`): the character, or EOF (`_IOERR`). `index` is the stream's in `_iob`.
pub(super) fn flush_and_put(c: u8, s: &mut File, index: Option<usize>) -> i32 {
    if s.flag & (IOWRT | IORW) == 0 || s.flag & IOSTRG != 0 {
        s.flag |= IOERR;
        return EOF;
    }
    if s.flag & IOREAD != 0 {
        s.cnt = 0;
        if s.flag & IOEOF == 0 {
            s.flag |= IOERR;
            return EOF;
        }
        s.ptr = s.base;
        s.flag &= !IOREAD;
    }
    s.flag |= IOWRT;
    s.flag &= !IOEOF;
    s.cnt = 0;
    let fd = s.file;
    if s.flag & BUFFERED == 0 {
        let standard = matches!(index, Some(1 | 2));
        if !(standard && lowio::is_device(fd)) {
            give_buffer(s);
        }
    }
    let ok = if s.flag & (IOMYBUF | IOYOURBUF) != 0 {
        let (count, bytes) = pending(s);
        let ok = count <= 0 || lowio::write(fd, bytes) == count;
        s.ptr = s.base;
        // SAFETY: the buffer's first byte, a `FILE` the C runtime keeps (see `with_stream`).
        unsafe { store(s, c) };
        s.cnt = s.bufsiz - 1;
        ok
    } else {
        lowio::write(fd, &[c]) == 1
    };
    if !ok {
        s.flag |= IOERR;
        return EOF;
    }
    c as i32
}

/// A character written to the stream (`putc`).
pub(super) fn put(c: u8, s: &mut File, index: Option<usize>) -> i32 {
    s.cnt -= 1;
    if s.cnt >= 0 {
        // SAFETY: `_cnt` counted the room.
        unsafe { store(s, c) };
        return c as i32;
    }
    flush_and_put(c, s, index)
}

/// The stream's buffer refilled from its descriptor, its first character taken (MSVC's
/// `_filbuf`): the character, or EOF (`_IOEOF` at the end, `_IOERR` on an error).
pub(super) fn fill(s: &mut File) -> i32 {
    // A stream that cannot read, or is writing (a `+` stream switches through fflush).
    if s.flag & (IOREAD | IORW) == 0 || s.flag & (IOWRT | IOSTRG) != 0 {
        s.flag |= IOERR;
        return EOF;
    }
    s.flag |= IOREAD;
    if s.flag & BUFFERED == 0 {
        give_buffer(s);
    } else {
        s.ptr = s.base;
    }
    // SAFETY: a `FILE` the C runtime keeps (see `with_stream`): its buffer, `_bufsiz` bytes at
    // `_base`, which the stream's lock keeps the call's.
    let buffer = unsafe { core::slice::from_raw_parts_mut(s.base, s.bufsiz as usize) };
    let count = lowio::read(s.file, buffer);
    if count <= 0 {
        s.flag |= if count == 0 { IOEOF } else { IOERR };
        s.cnt = 0;
        return EOF;
    }
    if s.flag & (IOWRT | IORW) == 0 && lowio::stopped_at_ctrl_z(s.file) {
        s.flag |= IOCTRLZ;
    }
    if s.bufsiz == SMALL_BUFFER && own_buffer(s) {
        s.bufsiz = STREAM_BUFFER as i32;
    }
    s.cnt = count - 1;
    // SAFETY: inside the bytes read.
    (unsafe { take(s) }) as i32
}

/// Whether the stream's buffer is the C runtime's own, of its size: neither a caller's nor one
/// setvbuf sized.
pub(super) fn own_buffer(s: &File) -> bool {
    s.flag & (IOMYBUF | IOSETVBUF) == IOMYBUF
}

/// A character read from the stream (`getc`).
pub(super) fn get(s: &mut File) -> i32 {
    s.cnt -= 1;
    if s.cnt >= 0 {
        // SAFETY: `_cnt` counted the bytes buffered.
        return (unsafe { take(s) }) as i32;
    }
    fill(s)
}

/// The buffer stdout or stderr is lent for a call, given to the stream.
pub(super) fn lend(s: &mut File, buffer: &mut [u8; STREAM_BUFFER]) {
    s.base = buffer.as_mut_ptr();
    s.ptr = s.base;
    s.cnt = STREAM_BUFFER as i32;
    s.bufsiz = STREAM_BUFFER as i32;
    s.flag |= IOWRT | IOYOURBUF | TEMPORARY;
}

/// The buffer lent for a call taken back from the stream, its bytes written first.
pub(super) fn give_back(s: &mut File) {
    flush(s);
    s.base = core::ptr::null_mut();
    s.ptr = core::ptr::null_mut();
    s.cnt = 0;
    s.bufsiz = 0;
    s.flag &= !(IOYOURBUF | TEMPORARY);
}

/// fflush: the stream's pending output written (every writing stream's for NULL); 0 or EOF.
///
/// # Safety
///
/// `stream` is null or a stream.
#[unsafe(export_name = "f2k_export_fflush")]
pub unsafe extern "C" fn fflush(stream: *mut File) -> i32 {
    if stream.is_null() {
        return flush_all();
    }
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| flush(s)) }
}

/// The stream's own buffer freed.
pub(super) fn free_buffer(s: &mut File) {
    if s.flag & IOMYBUF != 0 {
        // SAFETY: a `FILE` the C runtime keeps (see `with_stream`): with `_IOMYBUF`, `_base` is
        // the stream's own block of the C runtime's heap, forgotten below.
        unsafe { crate::heap::release(s.base) };
    }
    s.flag &= !(IOMYBUF | IOSETVBUF);
    s.base = core::ptr::null_mut();
    s.ptr = core::ptr::null_mut();
    s.cnt = 0;
}

/// setvbuf: the stream's buffering: `mode` `_IOFBF` (or `_IOLBF`, the same) with the caller's
/// buffer of `size` bytes, or one of the stream's own when it is NULL; `_IONBF` none. 0, or -1 for
/// a bad mode or size.
///
/// # Safety
///
/// `stream` is a stream; `buffer` is null or holds `size` bytes for the stream's life.
#[unsafe(export_name = "f2k_export_setvbuf")]
pub unsafe extern "C" fn setvbuf(
    stream: *mut File,
    buffer: *mut u8,
    mode: i32,
    size: usize,
) -> i32 {
    if mode != IONBF && (mode != IOFBF && mode != IOLBF || !(2..=i32::MAX as usize).contains(&size))
    {
        return -1;
    }
    let body = |s: &mut File, _| {
        flush(s);
        free_buffer(s);
        s.flag &= !(IOMYBUF | IOYOURBUF | IONBF | IOSETVBUF | TEMPORARY);
        let (base, size) = if mode == IONBF {
            s.flag |= IONBF;
            (core::ptr::addr_of_mut!(s.charbuf).cast::<u8>(), 2)
        } else if buffer.is_null() {
            let own = crate::heap::allocate(size, false);
            if own.is_null() {
                return -1;
            }
            s.flag |= IOMYBUF | IOSETVBUF;
            (own, size)
        } else {
            s.flag |= IOYOURBUF | IOSETVBUF;
            (buffer, size)
        };
        s.base = base;
        s.ptr = base;
        s.bufsiz = size as i32;
        s.cnt = 0;
        0
    };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, body) }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A stream reading over `buffer` as a fill left it: every byte buffered, none taken yet. Its
    /// descriptor is not open, so a refill fails (`_IOERR`).
    pub fn reading(buffer: &mut [u8]) -> File {
        File {
            base: buffer.as_mut_ptr(),
            ptr: buffer.as_mut_ptr(),
            cnt: buffer.len() as i32,
            bufsiz: buffer.len() as i32,
            flag: IOREAD | IOYOURBUF,
            file: 2000,
            ..File::UNUSED
        }
    }

    /// A stream writing into `buffer`, nothing pending.
    pub fn writing(buffer: &mut [u8]) -> File {
        File {
            base: buffer.as_mut_ptr(),
            ptr: buffer.as_mut_ptr(),
            cnt: buffer.len() as i32,
            bufsiz: buffer.len() as i32,
            flag: IOWRT | IOYOURBUF,
            file: 2000,
            ..File::UNUSED
        }
    }
}
