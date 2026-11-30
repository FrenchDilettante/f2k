//! The standard streams: the standard output's and error's writers, to a console as UTF-16 and
//! redirected as bytes in the OEM code page or as UTF-16LE, and the standard output's raw bytes.

use core::sync::atomic::{AtomicBool, Ordering};

use crate::output::{little_endian, Error, Sink, Writer, BUFFER};
use crate::sys::{
    last_error,
    oem_to_wide,
    write_all_by,
    written,
    GetConsoleMode,
    GetStdHandle,
    CP_OEMCP,
    STD_ERROR_HANDLE,
    STD_OUTPUT_HANDLE,
};

#[link(
    name = "kernel32",
    kind = "raw-dylib",
    import_name_type = "undecorated"
)]
unsafe extern "system" {
    /// UTF-16 units to a console's screen.
    fn WriteConsoleW(
        console: usize,
        buffer: *const u16,
        count: u32,
        written: *mut u32,
        reserved: usize,
    ) -> i32;
    /// Bytes to a file or pipe.
    fn WriteFile(
        file: usize,
        buffer: *const u8,
        count: u32,
        written: *mut u32,
        overlapped: usize,
    ) -> i32;
    /// UTF-16 units converted to a code page's bytes: the count written, zero on failure.
    fn WideCharToMultiByte(
        code_page: u32,
        flags: u32,
        wide: *const u16,
        wide_count: i32,
        bytes: *mut u8,
        byte_count: i32,
        default_char: *const u8,
        used_default: *mut i32,
    ) -> i32;
    /// Bytes to a console's screen, in its output code page.
    fn WriteConsoleA(
        console: usize,
        buffer: *const u8,
        count: u32,
        written: *mut u32,
        reserved: usize,
    ) -> i32;
}

/// Bytes to the standard output as they are: to a console in its output code page
/// (WriteConsoleA), to anything else unchanged (WriteFile), or, once [`set_unicode_output`] has
/// turned Unicode output on, read in the OEM code page and written as UTF-16LE (`cmd /u`'s `type`
/// of a file that is not Unicode).
pub fn write_stdout_bytes(bytes: &[u8]) -> Result<(), Error> {
    if UNICODE_OUTPUT.load(Ordering::Relaxed) {
        if let Stream::File(file) = Stream::standard(STD_OUTPUT_HANDLE) {
            // An OEM code page's byte is one unit at most: a chunk's units fit a buffer of
            // as many.
            let mut units = [0u16; BUFFER];
            let mut little = [0u8; 2 * BUFFER];
            for chunk in bytes.chunks(BUFFER) {
                let units = oem_to_wide(chunk, &mut units)?;
                write_all(file, little_endian(units, &mut little))?;
            }
            return Ok(());
        }
    }
    match Stream::standard(STD_OUTPUT_HANDLE) {
        Stream::Console(console) => write_all_by(bytes, |rest, at| {
            // SAFETY: the call reads `rest.len()` bytes of `rest` and writes a dword.
            unsafe { WriteConsoleA(console, rest.as_ptr(), rest.len() as u32, at, 0) }
        }),
        Stream::File(file) => write_all(file, bytes),
    }
}

/// Whether a redirected standard stream is written as UTF-16LE rather than OEM bytes: off until
/// [`set_unicode_output`] turns it on. The process's alone: a program it starts writes its own
/// way.
static UNICODE_OUTPUT: AtomicBool = AtomicBool::new(false);

/// From now on, the standard output and error, and [`write_stdout_bytes`]' bytes, reach a file or
/// a pipe as UTF-16LE without a byte-order mark (`on`, `cmd /u`), or as bytes in the OEM code page
/// (off, the default, `cmd /a`). A console is written UTF-16 either way.
pub fn set_unicode_output(on: bool) {
    UNICODE_OUTPUT.store(on, Ordering::Relaxed);
}

/// A standard stream, as Windows 2000's console programs write one: UTF-16 to a console, and to
/// anything else (a file, a pipe: the stream redirected) bytes in the OEM code page, or UTF-16LE
/// once [`set_unicode_output`] says so.
pub enum Stream {
    Console(usize),
    File(usize),
}

impl Stream {
    /// The standard handle `which` names, a console when GetConsoleMode takes it.
    pub(crate) fn standard(which: u32) -> Stream {
        // SAFETY: no pointers.
        let handle = unsafe { GetStdHandle(which) };
        // SAFETY: the call writes a dword.
        if written(|mode: *mut u32| unsafe { GetConsoleMode(handle, mode) }).is_ok() {
            Stream::Console(handle)
        } else {
            Stream::File(handle)
        }
    }
}

impl Sink for Stream {
    fn write(&mut self, units: &[u16]) -> Result<(), Error> {
        match *self {
            Stream::Console(console) => {
                let (at, count) = (units.as_ptr(), units.len() as u32);
                // SAFETY: the call reads `count` units of `units` and writes a dword.
                written(|done| unsafe { WriteConsoleW(console, at, count, done, 0) }).map(drop)
            }
            Stream::File(file) => {
                // Two bytes a unit at most, in a double-byte code page, and two a unit in
                // UTF-16LE: room for the [`BUFFER`] units a writer hands on at once.
                let mut bytes = [0u8; 2 * BUFFER];
                if UNICODE_OUTPUT.load(Ordering::Relaxed) {
                    return write_all(file, little_endian(units, &mut bytes));
                }
                // SAFETY: the call reads `units` and writes at most `bytes.len()` bytes; no
                // default character, no report of its use.
                let count = unsafe {
                    WideCharToMultiByte(
                        CP_OEMCP,
                        0,
                        units.as_ptr(),
                        units.len() as i32,
                        bytes.as_mut_ptr(),
                        bytes.len() as i32,
                        core::ptr::null(),
                        core::ptr::null_mut(),
                    )
                };
                if count <= 0 {
                    return Err(last_error());
                }
                write_all(file, &bytes[..count as usize])
            }
        }
    }
}

/// Write all of `bytes` to `file`.
pub(crate) fn write_all(file: usize, bytes: &[u8]) -> Result<(), Error> {
    write_all_by(bytes, |rest, at| {
        // SAFETY: the call reads `rest.len()` bytes of `rest` and writes a dword; no OVERLAPPED.
        unsafe { WriteFile(file, rest.as_ptr(), rest.len() as u32, at, 0) }
    })
}

/// The standard output's writer.
pub fn stdout() -> Writer<Stream> {
    Writer::new(Stream::standard(STD_OUTPUT_HANDLE))
}

/// The standard error's writer.
pub fn stderr() -> Writer<Stream> {
    Writer::new(Stream::standard(STD_ERROR_HANDLE))
}
