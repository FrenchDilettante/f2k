//! Block I/O: fread and fwrite, bytes through the stream's buffer.

use super::buffer::{fill, flush_and_put, put};
use super::print::output;
use super::table::with_stream;
use super::{EOF, IOREAD, IOWRT};
use crate::data::File;

/// `bytes` read through the stream's buffer, refilled as it empties: the count, short at the end
/// of the file or an error. A stream writing reads nothing (`_IOERR`, as fill sets it).
fn read_bytes(s: &mut File, bytes: &mut [u8]) -> usize {
    let mut done = 0;
    while done < bytes.len() {
        if s.flag & (IOREAD | IOWRT) == IOREAD && s.cnt > 0 {
            // What the buffer holds, at once.
            let count = (s.cnt as usize).min(bytes.len() - done);
            // SAFETY: a `FILE` the C runtime keeps (see `with_stream`): reading, its `_cnt` bytes
            // at `_ptr` are the buffer's.
            let held = unsafe { core::slice::from_raw_parts(s.ptr, count) };
            bytes[done..done + count].copy_from_slice(held);
            s.ptr = s.ptr.wrapping_add(count);
            s.cnt -= count as i32;
            done += count;
            continue;
        }
        match fill(s) {
            EOF => break,
            c => {
                bytes[done] = c as u8;
                done += 1;
            }
        }
    }
    done
}

/// A byte written to the stream: through its buffer while it is writing, else as the buffer's
/// first (a stream reading cannot switch at once: `_IOERR`, as flush_and_put sets it).
fn write_byte(c: u8, s: &mut File, index: Option<usize>) -> i32 {
    if s.flag & IOWRT != 0 {
        put(c, s, index)
    } else {
        flush_and_put(c, s, index)
    }
}

/// The bytes of `count` items of `size` bytes: none for an empty request, or one past the address
/// space.
fn total(size: usize, count: usize) -> Option<usize> {
    size.checked_mul(count).filter(|&total| total > 0)
}

/// fread: up to `count` items of `size` bytes from the stream into `buffer`: the count of complete
/// items (short at the end of the file or an error, feof and ferror tell which); 0 for an empty
/// request, the stream untouched.
///
/// # Safety
///
/// `buffer` holds `size * count` bytes; `stream` is a stream.
#[unsafe(export_name = "f2k_export_fread")]
pub unsafe extern "C" fn fread(
    buffer: *mut u8,
    size: usize,
    count: usize,
    stream: *mut File,
) -> usize {
    let Some(total) = total(size, count) else {
        return 0;
    };
    // SAFETY: the caller's buffer of `total` bytes, the call's alone.
    let bytes = unsafe { core::slice::from_raw_parts_mut(buffer, total) };
    // SAFETY: the caller's stream.
    unsafe { with_stream(stream, |s, _| read_bytes(s, bytes)) / size }
}

/// fwrite: `count` items of `size` bytes from `buffer` to the stream (stdout or stderr on a device
/// through a buffer lent for the call, as fputs writes): the count of items written whole; 0 for an
/// empty request.
///
/// # Safety
///
/// `buffer` holds `size * count` bytes; `stream` is a stream.
#[unsafe(export_name = "f2k_export_fwrite")]
pub unsafe extern "C" fn fwrite(
    buffer: *const u8,
    size: usize,
    count: usize,
    stream: *mut File,
) -> usize {
    let Some(total) = total(size, count) else {
        return 0;
    };
    // SAFETY: the caller's buffer of `total` bytes, unchanged during the call.
    let bytes = unsafe { core::slice::from_raw_parts(buffer, total) };
    let mut written = 0;
    // SAFETY: the caller's stream.
    unsafe {
        output(stream, |out| {
            for &byte in bytes.iter() {
                if write_byte(byte, out.file, out.index) == EOF {
                    break;
                }
                written += 1;
            }
            0
        })
    };
    written / size
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stdio::buffer::pending;
    use crate::stdio::buffer::tests::{reading, writing};
    use crate::stdio::position::{clearerr, file_position};
    use crate::stdio::{IOEOF, IOERR};

    /// fd's streams block, its text-mode reads: "ab\r\ncd\r\nef" is buffered as "ab\ncd\nef" (the
    /// descriptor 10 bytes in); fread takes what the buffer holds, its complete items counted, and
    /// ftell counts each LF still buffered as its CR LF. In binary mode the buffer is the file's.
    #[test]
    fn fread_and_ftell_count_the_files_bytes() {
        let mut text = *b"ab\ncd\nef";
        let mut file = reading(&mut text);
        let stream = core::ptr::addr_of_mut!(file);
        let mut out = [0u8; 16];
        // SAFETY: the test's stream and buffers.
        unsafe {
            assert_eq!(
                file_position(&*stream, 10, true, || true, || false).unwrap(),
                0
            );
            assert_eq!(fread(out.as_mut_ptr(), 1, 4, stream), 4);
            assert_eq!(&out[..4], b"ab\nc");
            assert_eq!(
                file_position(&*stream, 10, true, || true, || false).unwrap(),
                5
            );
            assert_eq!(fread(out.as_mut_ptr(), 3, 1, stream), 1);
            assert_eq!(&out[..3], b"d\ne");
            assert_eq!(
                file_position(&*stream, 10, true, || true, || false).unwrap(),
                9
            );
            // "f", then the refill fails: no whole item.
            assert_eq!(fread(out.as_mut_ptr(), 3, 1, stream), 0);
            assert_eq!(out[0], b'f');
            assert_eq!((*stream).flag & IOERR, IOERR);
            assert_eq!(fread(out.as_mut_ptr(), 0, 5, stream), 0);
            assert_eq!(fread(out.as_mut_ptr(), 5, 0, stream), 0);
        }
        let mut binary = *b"ab\r\ncd\r\nef";
        let mut file = reading(&mut binary);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: as above.
        unsafe {
            assert_eq!(fread(out.as_mut_ptr(), 2, 2, stream), 2);
            assert_eq!(&out[..4], b"ab\r\n");
            assert_eq!(
                file_position(&*stream, 10, false, || true, || false).unwrap(),
                4
            );
        }
    }

    /// fd's streams block, its text-mode writes: fwrite buffers the caller's bytes, its complete
    /// items counted, and ftell counts each LF pending as the CR LF it goes out as; a stream
    /// opened for reading takes none (`_IOERR`), and clearerr clears its indicators.
    #[test]
    fn fwrite_and_ftell_count_the_files_bytes() {
        let mut buffer = [0u8; 64];
        let mut file = writing(&mut buffer);
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: the test's stream and buffers.
        unsafe {
            assert_eq!(
                file_position(&*stream, 0, true, || true, || false).unwrap(),
                0
            );
            assert_eq!(fwrite(b"ab\ncd\n".as_ptr(), 1, 6, stream), 6);
            assert_eq!(
                file_position(&*stream, 0, true, || true, || false).unwrap(),
                8
            );
            assert_eq!(fwrite(b"xy\nz".as_ptr(), 2, 2, stream), 2);
            assert_eq!(
                file_position(&*stream, 0, true, || true, || false).unwrap(),
                13
            );
            assert_eq!(
                file_position(&*stream, 0, false, || true, || false).unwrap(),
                10
            );
            assert_eq!(fwrite(b"q".as_ptr(), 1, 0, stream), 0);
            assert_eq!(fwrite(b"q".as_ptr(), 0, 1, stream), 0);
            assert_eq!(pending(&*stream).1, b"ab\ncd\nxy\nz");
        }
        let mut text = *b"ab";
        let mut file = File {
            flag: IOREAD,
            ..reading(&mut text)
        };
        let stream = core::ptr::addr_of_mut!(file);
        // SAFETY: as above.
        unsafe {
            assert_eq!(fwrite(b"x".as_ptr(), 1, 1, stream), 0);
            assert_eq!((*stream).flag & IOERR, IOERR);
            (*stream).flag |= IOEOF;
            clearerr(stream);
            assert_eq!((*stream).flag & (IOERR | IOEOF), 0);
        }
    }
}
