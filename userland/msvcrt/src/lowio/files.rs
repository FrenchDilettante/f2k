//! The descriptor layer's file operations: `_open`, `_close`, `_dup` and `_dup2`, `_setmode`,
//! `_pipe`, and the reads, writes and seeks, with the text mode's translation. As fd's and
//! crt's captures pin them:
//!
//! - `_open` opens a file by name on the lowest free descriptor, as MSDN documents its flags
//!   ([`open_plan`]); spawn's crtfds capture pins its descriptors and the flags a child is handed:
//!   0x01 for a file read in binary, 0xA1 for one written appending in text, none for one opened
//!   `_O_NOINHERIT`.
//! - `_close` closes the handle too; `_dup` duplicates it (the file position shared) onto the
//!   lowest free descriptor, `_dup2` onto the one named, closing what it held. In a console
//!   program, descriptors 0 to 2 keep the standard handles in step (SetStdHandle). Descriptors 1
//!   and 2 sharing one handle, closing one leaves it open for the other.
//! - Text mode writes each LF as CR LF (`_write` answers the caller's bytes, `_tell` sees the
//!   file's); it reads CR LF as LF and stops at Ctrl-Z (a file's end, for a file; a device reads on
//!   at its next read: [`translate`]). A file opened for reading and writing in text mode loses a
//!   trailing Ctrl-Z as it opens, so that appending follows the text ([`cut_ctrl_z`]).
//! - `_setmode` answers the previous mode (`_O_TEXT` or `_O_BINARY`); another mode is EINVAL.
//! - `_pipe` makes an anonymous pipe's two ends the two lowest free descriptors, the read end first
//!   ([`pipe_mode`]), as pipe's crt capture pins them: both handles inheritable unless
//!   `_O_NOINHERIT`. A pipe's write end closed reads as the end of the file (ERROR_BROKEN_PIPE, 0
//!   bytes, errno untouched); in text mode a CR at a read's end waits for the next byte, which is
//!   kept for the next read when it is no LF, and a Ctrl-Z ends the pipe as it ends a file. A write
//!   once the read end is closed is ERROR_NO_DATA (EINVAL).
//!
//! The descriptor table, the standard handles and what a child inherits are the parent module's
//! ([`super`]).

use core::ffi::CStr;

// GetFileType's answers.
use rtl::file::FILE_TYPE_UNKNOWN;
// CreateFileA's values `_open` asks with: the access, the sharing (`_SH_DENYNO`: both ways),
// the dispositions and the attributes.
use rtl::file::{
    CREATE_ALWAYS,
    CREATE_NEW,
    FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_TEMPORARY,
    FILE_FLAG_DELETE_ON_CLOSE,
    FILE_FLAG_RANDOM_ACCESS,
    FILE_FLAG_SEQUENTIAL_SCAN,
    FILE_SHARE_READ,
    FILE_SHARE_WRITE,
    OPEN_ALWAYS,
    OPEN_EXISTING,
    TRUNCATE_EXISTING,
};
// Win32 errors the layer tells apart.
// SetFilePointer's origins.
use rtl::file::{FILE_BEGIN, FILE_CURRENT, FILE_END};
use rtl::nt::access::{DELETE, GENERIC_READ, GENERIC_WRITE};
use rtl::winerror::{ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_NEGATIVE_SEEK};

use super::{
    follow_standard,
    hold,
    holding,
    install,
    is_device,
    none_free,
    not_open,
    open,
    type_flags,
    update,
    with_table,
    Descriptor,
    Reservation,
    CTRL_Z,
    DESCRIPTORS,
    FAPPEND,
    FCRLF,
    FDEV,
    FEOF,
    FNOINHERIT,
    FOPEN,
    FPIPE,
    FTEXT,
    O_ACCESS,
    O_APPEND,
    O_BINARY,
    O_CREAT,
    O_EXCL,
    O_NOINHERIT,
    O_RANDOM,
    O_RDONLY,
    O_RDWR,
    O_SEQUENTIAL,
    O_SHORT_LIVED,
    O_TEMPORARY,
    O_TEXT,
    O_TRUNC,
    O_WRONLY,
    S_IWRITE,
};
use crate::kernel32::{self, Win32Error};
use crate::thread::{self, set_dos_error, set_errno, EBADF, EINVAL, ENFILE, ENOSPC};

/// What `_open` asks CreateFileA for and the descriptor it makes: the access, the disposition, the
/// new file's attributes, whether the handle is inheritable, and the descriptor's mode flags (its
/// type's are the handle's, added once it is open).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpenPlan {
    access: u32,
    disposition: u32,
    attributes: u32,
    inherit: bool,
    mode: u8,
}

/// `_open`'s plan for `oflag`, `pmode` (looked at only with `_O_CREAT`) and `_fmode`'s value
/// `fmode`, as MSDN's `_open` documents the flags: the access mode `_O_RDONLY`, `_O_WRONLY` or
/// `_O_RDWR` (any other is none: EINVAL); `_O_CREAT` creates a missing file (failing on an
/// existing one with `_O_EXCL`, truncating it with `_O_TRUNC`), read-only when `pmode` lacks
/// `_S_IWRITE`; `_O_TRUNC` alone truncates an existing file; `_O_APPEND` writes at the end;
/// `_O_BINARY` or `_O_TEXT` sets the translation (`_O_BINARY` deciding when both are given), else
/// `_fmode` does (text unless it is `_O_BINARY`); `_O_NOINHERIT` keeps the handle and the
/// descriptor from a child. The hints are CreateFileA's flags, as VC6's `_open` passes them:
/// `_O_TEMPORARY` deletes the file at its last handle's close (DELETE access asked too),
/// `_O_SHORT_LIVED` makes it a temporary file (kept: fd's modes capture), `_O_SEQUENTIAL` or else
/// `_O_RANDOM` says how it is read.
fn open_plan(oflag: i32, pmode: i32, fmode: i32) -> Option<OpenPlan> {
    let access = match oflag & O_ACCESS {
        O_RDONLY => GENERIC_READ,
        O_WRONLY => GENERIC_WRITE,
        O_RDWR => GENERIC_READ | GENERIC_WRITE,
        _ => return None,
    };
    let disposition = match (
        oflag & O_CREAT != 0,
        oflag & O_EXCL != 0,
        oflag & O_TRUNC != 0,
    ) {
        (true, true, _) => CREATE_NEW,
        (true, false, true) => CREATE_ALWAYS,
        (true, false, false) => OPEN_ALWAYS,
        (false, _, true) => TRUNCATE_EXISTING,
        (false, _, false) => OPEN_EXISTING,
    };
    let mut access = access;
    let mut attributes = if oflag & O_CREAT != 0 && pmode & S_IWRITE == 0 {
        FILE_ATTRIBUTE_READONLY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    if oflag & O_TEMPORARY != 0 {
        attributes |= FILE_FLAG_DELETE_ON_CLOSE;
        access |= DELETE;
    }
    if oflag & O_SHORT_LIVED != 0 {
        attributes |= FILE_ATTRIBUTE_TEMPORARY;
    }
    if oflag & O_SEQUENTIAL != 0 {
        attributes |= FILE_FLAG_SEQUENTIAL_SCAN;
    } else if oflag & O_RANDOM != 0 {
        attributes |= FILE_FLAG_RANDOM_ACCESS;
    }
    let text = if oflag & O_BINARY != 0 {
        false
    } else if oflag & O_TEXT != 0 {
        true
    } else {
        fmode != O_BINARY
    };
    let inherit = oflag & O_NOINHERIT == 0;
    let mut mode = FOPEN;
    if text {
        mode |= FTEXT;
    }
    if oflag & O_APPEND != 0 {
        mode |= FAPPEND;
    }
    if !inherit {
        mode |= FNOINHERIT;
    }
    Some(OpenPlan {
        access,
        disposition,
        attributes,
        inherit,
        mode,
    })
}

/// _open: the file `name` opened (or created) as `oflag` says (see [`open_plan`]), shared for
/// reading and writing (`_SH_DENYNO`), on the lowest free descriptor. -1 with EINVAL for an access
/// mode that is none, EMFILE when no descriptor is free, and errno and `_doserrno` from
/// CreateFileA's error when the file cannot be opened.
///
/// cdecl: the caller pushes the arguments and takes them back, so the optional `pmode` is this
/// function's third parameter, read only with `_O_CREAT` (MSDN's prototype: `_open(filename,
/// oflag [, pmode])`).
///
/// # Safety
///
/// `name` is a NUL-terminated string; `pmode` is passed when `oflag` holds `_O_CREAT`.
#[unsafe(export_name = "f2k_export__open")]
pub unsafe extern "C" fn open_file(name: *const u8, oflag: i32, pmode: i32) -> i32 {
    // SAFETY: the caller's NUL-terminated name, unchanged during the call.
    let name = unsafe { CStr::from_ptr(name.cast()) };
    let pmode = if oflag & O_CREAT != 0 { pmode } else { 0 };
    let Some(plan) = open_plan(oflag, pmode, crate::data::FMODE.read()) else {
        set_errno(EINVAL);
        thread::set_doserrno(0);
        return -1;
    };
    // The descriptor is held for the open, without the table's lock: CreateFileA can wait (on a
    // device, a pipe, a file system).
    let Some(reservation) = Reservation::lowest() else {
        return -1;
    };
    let security = crate::imports::SecurityAttributes::inheritable(plan.inherit);
    let opened = kernel32::create_file(
        name,
        plan.access,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        Some(&security),
        plan.disposition,
        plan.attributes,
    );
    let handle = match opened {
        Ok(handle) => handle,
        Err(Win32Error(error)) => {
            set_dos_error(error);
            return -1;
        }
    };
    let kind = kernel32::file_type(handle);
    if kind == FILE_TYPE_UNKNOWN {
        let _ = kernel32::close_handle(handle);
        not_open();
        return -1;
    }
    let flags = plan.mode | type_flags(kind);
    if flags & (FDEV | FPIPE) == 0 && flags & FTEXT != 0 && oflag & O_RDWR != 0 {
        if let Err(Win32Error(error)) = cut_ctrl_z(handle) {
            let _ = kernel32::close_handle(handle);
            set_dos_error(error);
            return -1;
        }
    }
    install(reservation, Descriptor::open(handle, flags))
}

/// A file opened for reading and writing in text mode, its last byte cut off when it is a Ctrl-Z,
/// so that what is appended follows the text, not the Ctrl-Z that ends it (VC6's `_open`; fd's
/// textmode capture: `"a+"` appends "def" to "abc^Z" as "abcdef", `"a"` and `"a+b"` after the
/// Ctrl-Z, and `_O_RDWR | _O_TEXT` alone cuts it). The position is the file's start after it; an
/// empty file (its last byte before the start: ERROR_NEGATIVE_SEEK) is left alone.
fn cut_ctrl_z(handle: usize) -> Result<(), Win32Error> {
    let last = match kernel32::set_file_pointer(handle, -1, FILE_END) {
        Ok(last) => last,
        Err(Win32Error(ERROR_NEGATIVE_SEEK)) => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut byte = [0u8];
    if kernel32::read_file(handle, &mut byte) == Ok(1) && byte[0] == CTRL_Z {
        kernel32::set_file_pointer(handle, last as i32, FILE_BEGIN)?;
        kernel32::set_end_of_file(handle)?;
    }
    kernel32::set_file_pointer(handle, 0, FILE_BEGIN)?;
    Ok(())
}

/// `_pipe`'s descriptors' mode flags for `textmode` and `_fmode`'s value `fmode`, and whether the
/// pipe's handles are inheritable, as MSDN's `_pipe` documents its flags: `_O_BINARY` or `_O_TEXT`
/// sets the translation (`_O_BINARY` deciding when both are given, as `_open`'s), else `_fmode`
/// does (text unless it is `_O_BINARY`); `_O_NOINHERIT` keeps both ends from a child, their
/// handles and their descriptors. Both ends are pipes (FPIPE).
fn pipe_mode(textmode: i32, fmode: i32) -> (u8, bool) {
    let text = if textmode & O_BINARY != 0 {
        false
    } else if textmode & O_TEXT != 0 {
        true
    } else {
        fmode != O_BINARY
    };
    let inherit = textmode & O_NOINHERIT == 0;
    let mut mode = FPIPE;
    if text {
        mode |= FTEXT;
    }
    if !inherit {
        mode |= FNOINHERIT;
    }
    (mode, inherit)
}

/// `_pipe`'s work: an anonymous pipe of quota `size` (0: the default) made through CreatePipe, its
/// read end and its write end on the two lowest free descriptors, in that order ([`pipe_mode`]
/// says how): the two descriptors. None with EMFILE when two descriptors are not free (checked
/// first: no pipe is made), ENFILE with CreatePipe's error as `_doserrno` when the pipe cannot be
/// made (MSDN: "system file table overflow").
pub fn pipe(size: u32, textmode: i32) -> Option<[i32; 2]> {
    let (mode, inherit) = pipe_mode(textmode, crate::data::FMODE.read());
    // Both held while CreatePipe runs, without the table's lock.
    let read = Reservation::lowest()?;
    let write = Reservation::lowest()?;
    let security = crate::imports::SecurityAttributes::inheritable(inherit);
    let (read_end, write_end) = match kernel32::create_pipe(Some(&security), size) {
        Ok(ends) => ends,
        Err(Win32Error(error)) => {
            set_errno(ENFILE);
            thread::set_doserrno(error);
            return None;
        }
    };
    let read = install(read, Descriptor::open(read_end, mode));
    if read < 0 {
        drop(write);
        let _ = kernel32::close_handle(write_end);
        return None;
    }
    let write = install(write, Descriptor::open(write_end, mode));
    if write < 0 {
        close(read);
        none_free();
        return None;
    }
    Some([read, write])
}

/// _pipe: an anonymous pipe, its read end's descriptor into `fds[0]` and its write end's into
/// `fds[1]` (see [`pipe`]); 0, or -1 (`fds` unchanged). A null `fds` is EINVAL.
///
/// # Safety
///
/// `fds` is null or holds two writable ints.
#[unsafe(export_name = "f2k_export__pipe")]
pub unsafe extern "C" fn pipe_export(fds: *mut i32, size: u32, textmode: i32) -> i32 {
    // SAFETY: the caller's array of two ints, or null.
    let Some(fds) = (unsafe { fds.cast::<[i32; 2]>().as_mut() }) else {
        set_errno(EINVAL);
        thread::set_doserrno(0);
        return -1;
    };
    match pipe(size, textmode) {
        Some(ends) => {
            *fds = ends;
            0
        }
        None => -1,
    }
}

/// _get_osfhandle: the descriptor's handle; -1 with EBADF when it is not open.
#[unsafe(export_name = "f2k_export__get_osfhandle")]
pub extern "C" fn get_osfhandle(fd: i32) -> isize {
    match open(fd) {
        Some(entry) => entry.handle as isize,
        None => -1,
    }
}

/// _isatty: the descriptor's character-device flag (0x40) when it is a character device (the
/// console, `NUL`), 0 otherwise (a file, a pipe, a descriptor not open), errno untouched.
#[unsafe(export_name = "f2k_export__isatty")]
pub extern "C" fn isatty(fd: i32) -> i32 {
    if is_device(fd) {
        i32::from(FDEV)
    } else {
        0
    }
}

/// _close: the descriptor and its handle closed; -1 with EBADF when it is not open. Descriptors 1
/// and 2 on one handle, the other keeps it open. The descriptor's lock is held throughout, the
/// table's only to look at it and to free it: the descriptor stays reserved across CloseHandle.
#[unsafe(export_name = "f2k_export__close")]
pub extern "C" fn close(fd: i32) -> i32 {
    let _io = hold(fd);
    let Some((reservation, handle)) = Reservation::closing(fd) else {
        return -1;
    };
    let mut result = 0;
    if let Some(Err(Win32Error(error))) = handle.map(kernel32::close_handle) {
        set_dos_error(error);
        result = -1;
    }
    drop(reservation);
    follow_standard(fd as usize, 0);
    result
}

/// A handle duplicated within the process, inheritable, its access the same; none (errno from the
/// error) when it cannot be.
fn duplicate(handle: usize) -> Option<usize> {
    kernel32::duplicate_inheritable(handle)
        .map_err(|Win32Error(error)| set_dos_error(error))
        .ok()
}

/// _dup: a second descriptor for the same file, the lowest free one. The descriptor's lock is held,
/// so it is not closed while its handle is duplicated.
#[unsafe(export_name = "f2k_export__dup")]
pub extern "C" fn dup(fd: i32) -> i32 {
    let _io = hold(fd);
    let Some(entry) = open(fd) else {
        return -1;
    };
    let Some(reservation) = Reservation::lowest() else {
        return -1;
    };
    let Some(copy) = duplicate(entry.handle) else {
        return -1;
    };
    install(
        reservation,
        Descriptor::open(copy, entry.flags & !(FNOINHERIT | FEOF)),
    )
}

/// _dup2: descriptor `to` made a second descriptor for `from`'s file, closing what it held. Both
/// descriptors' locks are held (in ascending order), and `to` changes in one step under the table's
/// lock, so no open takes it between its close and its reuse. One that an open has reserved is
/// taken over: the open finds another.
#[unsafe(export_name = "f2k_export__dup2")]
pub extern "C" fn dup2(from: i32, to: i32) -> i32 {
    let _first = hold(from.min(to));
    let _second = if from == to { None } else { hold(from.max(to)) };
    let Some(entry) = open(from) else {
        return -1;
    };
    if !(0..DESCRIPTORS as i32).contains(&to) {
        not_open();
        return -1;
    }
    if from == to {
        return 0;
    }
    let Some(copy) = duplicate(entry.handle) else {
        return -1;
    };
    let to = to as usize;
    let replaced = with_table(|table| {
        let old = table.entries[to];
        // Descriptors 1 and 2 on one handle: the other keeps it.
        let shared = (to == 1 || to == 2) && {
            let other = table.entries[3 - to];
            other.is_open() && other.handle == old.handle
        };
        table.entries[to] = Descriptor::open(copy, entry.flags & !(FNOINHERIT | FEOF));
        (old.is_open() && !shared).then_some(old.handle)
    });
    if let Some(Err(Win32Error(error))) = replaced.map(kernel32::close_handle) {
        set_dos_error(error);
    }
    follow_standard(to, copy);
    0
}

/// _setmode: the descriptor's translation mode set; the previous one.
#[unsafe(export_name = "f2k_export__setmode")]
pub extern "C" fn setmode(fd: i32, mode: i32) -> i32 {
    let _io = hold(fd);
    let Some(entry) = open(fd) else {
        return -1;
    };
    let previous = if entry.flags & FTEXT != 0 {
        O_TEXT
    } else {
        O_BINARY
    };
    let text = match mode {
        O_TEXT => true,
        O_BINARY => false,
        _ => {
            set_errno(EINVAL);
            return -1;
        }
    };
    update(fd, entry.handle, |entry| {
        if text {
            entry.flags |= FTEXT;
        } else {
            entry.flags &= !FTEXT;
        }
    });
    previous
}

/// The descriptor's file pointer moved (SetFilePointer's methods), its end-of-file mark cleared;
/// the new position, or -1. The descriptor's lock is held across SetFilePointer, the table's is
/// not.
pub fn seek(fd: i32, offset: i32, origin: u32) -> i32 {
    let _io = hold(fd);
    let Some(entry) = open(fd) else {
        return -1;
    };
    let position = match kernel32::set_file_pointer(entry.handle, offset, origin) {
        Ok(position) => position,
        Err(Win32Error(error)) => {
            set_dos_error(error);
            return -1;
        }
    };
    update(fd, entry.handle, |entry| entry.flags &= !FEOF);
    position as i32
}

/// _tell: the descriptor's file position.
#[unsafe(export_name = "f2k_export__tell")]
pub extern "C" fn tell(fd: i32) -> i32 {
    seek(fd, 0, 1)
}

/// _write: `count` bytes to the descriptor (see [`write`]).
///
/// # Safety
///
/// `buffer` holds `count` bytes.
#[unsafe(export_name = "f2k_export__write")]
pub unsafe extern "C" fn write_export(fd: i32, buffer: *const u8, count: u32) -> i32 {
    let bytes = if count == 0 {
        &[][..]
    } else {
        // SAFETY: the caller's buffer of `count` bytes, unchanged during the call.
        unsafe { core::slice::from_raw_parts(buffer, count as usize) }
    };
    write(fd, bytes)
}

/// `bytes` to the descriptor, each LF as CR LF in text mode, at the file's end when it appends;
/// the count of `bytes` written, or -1 (EBADF for a descriptor not open or not writable, ENOSPC
/// when nothing could be written). The descriptor's lock is held across WriteFile (so two threads'
/// writes to one descriptor do not interleave); the table's is taken only to read the descriptor.
pub fn write(fd: i32, bytes: &[u8]) -> i32 {
    holding(fd, || write_held(fd, bytes))
}

/// [`write`]'s work, under the descriptor's lock.
fn write_held(fd: i32, bytes: &[u8]) -> i32 {
    let Some(entry) = open(fd) else {
        return -1;
    };
    if bytes.is_empty() {
        return 0;
    }
    let (handle, flags) = (entry.handle, entry.flags);
    if flags & FAPPEND != 0 {
        seek(fd, 0, 2);
    }
    let (mut consumed, mut stored, mut failure) = (0usize, 0usize, None);
    if flags & FTEXT == 0 {
        match kernel32::write_file(handle, bytes) {
            Ok(written) => {
                consumed = written;
                stored = written;
            }
            Err(Win32Error(error)) => failure = Some(error),
        }
    } else {
        // The translation, a chunk at a time.
        let mut chunk = [0u8; 1024];
        let mut at = 0;
        while at < bytes.len() {
            let (mut length, start) = (0, at);
            while at < bytes.len() && length < chunk.len() - 1 {
                if bytes[at] == b'\n' {
                    chunk[length] = b'\r';
                    length += 1;
                }
                chunk[length] = bytes[at];
                length += 1;
                at += 1;
            }
            match kernel32::write_file(handle, &chunk[..length]) {
                Ok(written) => {
                    stored += written;
                    if written < length {
                        // A full disk: the caller's bytes whose translation went out whole.
                        let mut out = 0;
                        for &byte in &bytes[start..at] {
                            out += if byte == b'\n' { 2 } else { 1 };
                            if out > written {
                                break;
                            }
                            consumed += 1;
                        }
                        break;
                    }
                    consumed += at - start;
                }
                Err(Win32Error(error)) => {
                    failure = Some(error);
                    break;
                }
            }
        }
    }
    if stored == 0 {
        if let Some(error) = failure {
            if error == ERROR_ACCESS_DENIED {
                set_errno(EBADF);
                thread::set_doserrno(error);
            } else {
                set_dos_error(error);
            }
            return -1;
        }
        if flags & FDEV != 0 && bytes[0] == CTRL_Z {
            return 0;
        }
        set_errno(ENOSPC);
        thread::set_doserrno(0);
        return -1;
    }
    consumed as i32
}

/// _read: up to `count` bytes from the descriptor into `buffer` (see [`read`]).
///
/// # Safety
///
/// `buffer` has room for `count` bytes.
#[unsafe(export_name = "f2k_export__read")]
pub unsafe extern "C" fn read_export(fd: i32, buffer: *mut u8, count: u32) -> i32 {
    let bytes = if count == 0 {
        &mut [][..]
    } else {
        // SAFETY: the caller's room for `count` bytes, the call's alone while it runs.
        unsafe { core::slice::from_raw_parts_mut(buffer, count as usize) }
    };
    read(fd, bytes)
}

/// The descriptor's next bytes into `bytes`, CR LF read as LF and Ctrl-Z the end of a file in
/// text mode: the count, 0 at the end, -1 (errno) on an error. The descriptor's lock is held across
/// ReadFile; the table's is taken only to read the descriptor and write back its byte read ahead
/// and its end-of-file mark: a thread waiting on the console does not stop another's output.
pub fn read(fd: i32, bytes: &mut [u8]) -> i32 {
    holding(fd, || read_held(fd, bytes))
}

/// [`read`]'s work, under the descriptor's lock.
fn read_held(fd: i32, bytes: &mut [u8]) -> i32 {
    let Some(entry) = open(fd) else {
        return -1;
    };
    let (handle, flags, count) = (entry.handle, entry.flags, bytes.len());
    if count == 0 || flags & FEOF != 0 {
        return 0;
    }
    let mut got = 0;
    if entry.ahead != 0x100 && flags & (FPIPE | FDEV) != 0 {
        // Taken under the table's lock, and the entry checked still open over the same handle.
        let ahead = update(fd, handle, |entry| {
            core::mem::replace(&mut entry.ahead, 0x100)
        });
        if let Some(ahead) = ahead.filter(|&ahead| ahead != 0x100) {
            bytes[0] = ahead as u8;
            got = 1;
        }
    }
    if got < count {
        match kernel32::read_file(handle, &mut bytes[got..]) {
            Ok(read) => got += read,
            Err(Win32Error(ERROR_BROKEN_PIPE)) => return got as i32,
            Err(Win32Error(error @ ERROR_ACCESS_DENIED)) => {
                set_errno(EBADF);
                thread::set_doserrno(error);
                return -1;
            }
            Err(Win32Error(error)) => {
                set_dos_error(error);
                return -1;
            }
        }
    }
    if flags & FTEXT == 0 {
        return got as i32;
    }
    // FCRLF: the raw bytes start with an LF (the CR before it dropped by the last read).
    let starts_with_lf = got > 0 && bytes[0] == b'\n';
    update(fd, handle, |entry| {
        if starts_with_lf {
            entry.flags |= FCRLF;
        } else {
            entry.flags &= !FCRLF;
        }
    });
    let (to, ending) = translate(&mut bytes[..got], flags, || {
        let mut next = [0u8];
        (kernel32::read_file(handle, &mut next) == Ok(1)).then_some(next[0])
    });
    match ending {
        Ending::Text => {}
        Ending::CtrlZ => {
            // A file's end; a device reads on past it, the rest of its bytes dropped.
            if flags & FDEV == 0 {
                update(fd, handle, |entry| entry.flags |= FEOF);
            }
        }
        Ending::Ahead(next) => {
            if flags & (FPIPE | FDEV) != 0 {
                update(fd, handle, |entry| entry.ahead = u16::from(next));
            } else {
                // The byte given back to the file, for the next read.
                let _ = kernel32::set_file_pointer(handle, -1, FILE_CURRENT);
            }
        }
    }
    to as i32
}

/// How a text-mode read's translation ([`translate`]) ended, beyond its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ending {
    /// At the bytes' end.
    Text,
    /// At a Ctrl-Z, which a file's read takes as its end (a device's reads go on).
    CtrlZ,
    /// After a CR last, whose next byte, read ahead, belongs to the next read: kept for it on a
    /// pipe or a device, given back to a file.
    Ahead(u8),
}

/// A text-mode read's bytes translated in place, as VC6's `_read` translates them: CR LF to LF, a
/// lone CR kept, and a Ctrl-Z the end of what the read hands back. A CR last waits for the next
/// byte, which `peek` reads ahead (none at the end or on an error: the CR is kept): an LF makes
/// the pair an LF, which a device or a pipe takes now; a file takes it now only when the CR is the
/// read's first byte, else the CR is dropped and the LF given back to start the next read (which
/// FCRLF marks). Any other byte keeps the CR and is the next read's. The bytes handed back, and
/// how the translation ended. `flags` are the descriptor's: FPIPE or FDEV for a pipe or a device,
/// neither for a file. A Ctrl-Z ends a device's read too, the bytes after it dropped (fd's
/// conctrlz capture: the console line "abc^Z" reads "abc"), but not its later reads.
fn translate(bytes: &mut [u8], flags: u8, peek: impl FnOnce() -> Option<u8>) -> (usize, Ending) {
    let stream_like = flags & (FPIPE | FDEV) != 0;
    let got = bytes.len();
    let (mut from, mut to) = (0, 0);
    while from < got {
        let byte = bytes[from];
        if byte == CTRL_Z {
            return (to, Ending::CtrlZ);
        }
        if byte != b'\r' {
            bytes[to] = byte;
            to += 1;
            from += 1;
            continue;
        }
        if from + 1 < got {
            if bytes[from + 1] == b'\n' {
                bytes[to] = b'\n';
                from += 2;
            } else {
                bytes[to] = b'\r';
                from += 1;
            }
            to += 1;
            continue;
        }
        // A CR last: the next byte decides.
        let Some(next) = peek() else {
            bytes[to] = b'\r';
            return (to + 1, Ending::Text);
        };
        if stream_like {
            if next == b'\n' {
                bytes[to] = b'\n';
                return (to + 1, Ending::Text);
            }
            bytes[to] = b'\r';
            return (to + 1, Ending::Ahead(next));
        }
        if to == 0 && next == b'\n' {
            bytes[to] = b'\n';
            return (to + 1, Ending::Text);
        }
        if next == b'\n' {
            return (to, Ending::Ahead(next));
        }
        bytes[to] = b'\r';
        return (to + 1, Ending::Ahead(next));
    }
    (to, Ending::Text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `bytes` translated as a read of a descriptor with `flags` translates them, the byte after
    /// them `next` (none: the end): what the read hands back, and how it ended.
    fn translated(bytes: &[u8], flags: u8, next: Option<u8>) -> (Vec<u8>, Ending) {
        let mut buffer = bytes.to_vec();
        let (count, ending) = translate(&mut buffer, flags, || next);
        buffer.truncate(count);
        (buffer, ending)
    }

    /// CR LF reads as LF and a lone CR as itself; a Ctrl-Z ends the read (fd's textmode capture:
    /// "ab^Zcd" reads "ab"; its conctrlz capture: the console's "abc^Z" reads "abc").
    #[test]
    fn a_text_read_translates_its_bytes() {
        assert_eq!(
            translated(b"a\r\nb\rc", 0, None),
            (b"a\nb\rc".to_vec(), Ending::Text)
        );
        assert_eq!(
            translated(b"ab\x1Acd", 0, None),
            (b"ab".to_vec(), Ending::CtrlZ)
        );
        assert_eq!(
            translated(b"abc\x1A\r\n", FDEV, None),
            (b"abc".to_vec(), Ending::CtrlZ)
        );
    }

    /// A CR last: the byte after it decides. A file's read drops the CR before an LF and gives
    /// the LF back for the next read, unless the CR is all it read; any other byte goes back, the
    /// CR kept. A pipe's or a device's read takes the LF now, and keeps any other byte for the
    /// next read. At the end, the CR is kept.
    #[test]
    fn a_cr_last_waits_for_the_next_byte() {
        assert_eq!(
            translated(b"ab\r", 0, Some(b'\n')),
            (b"ab".to_vec(), Ending::Ahead(b'\n'))
        );
        assert_eq!(
            translated(b"\r", 0, Some(b'\n')),
            (b"\n".to_vec(), Ending::Text)
        );
        assert_eq!(
            translated(b"ab\r", 0, Some(b'x')),
            (b"ab\r".to_vec(), Ending::Ahead(b'x'))
        );
        assert_eq!(
            translated(b"ab\r", FPIPE, Some(b'\n')),
            (b"ab\n".to_vec(), Ending::Text)
        );
        assert_eq!(
            translated(b"ab\r", FDEV, Some(b'x')),
            (b"ab\r".to_vec(), Ending::Ahead(b'x'))
        );
        assert_eq!(
            translated(b"ab\r", 0, None),
            (b"ab\r".to_vec(), Ending::Text)
        );
    }

    fn plan(oflag: i32, pmode: i32, fmode: i32) -> OpenPlan {
        open_plan(oflag, pmode, fmode).expect("an access mode")
    }

    /// The access mode is the low two bits: read, write, both; the fourth value is none.
    #[test]
    fn the_access_mode_is_the_low_bits() {
        assert_eq!(plan(O_RDONLY, 0, 0).access, GENERIC_READ);
        assert_eq!(plan(O_WRONLY, 0, 0).access, GENERIC_WRITE);
        assert_eq!(plan(O_RDWR, 0, 0).access, GENERIC_READ | GENERIC_WRITE);
        assert_eq!(open_plan(O_ACCESS, 0, 0), None);
    }

    /// `_O_CREAT`, `_O_EXCL` and `_O_TRUNC` choose the disposition; `_O_EXCL` alone means
    /// nothing; a file created without `_S_IWRITE` is read-only.
    #[test]
    fn the_creation_flags_choose_the_disposition() {
        let disposition = |oflag| plan(O_WRONLY | oflag, S_IWRITE, 0).disposition;
        assert_eq!(disposition(0), OPEN_EXISTING);
        assert_eq!(disposition(O_EXCL), OPEN_EXISTING);
        assert_eq!(disposition(O_TRUNC), TRUNCATE_EXISTING);
        assert_eq!(disposition(O_CREAT), OPEN_ALWAYS);
        assert_eq!(disposition(O_CREAT | O_TRUNC), CREATE_ALWAYS);
        assert_eq!(disposition(O_CREAT | O_EXCL), CREATE_NEW);
        assert_eq!(disposition(O_CREAT | O_EXCL | O_TRUNC), CREATE_NEW);
        let attributes = |oflag, pmode| plan(O_WRONLY | oflag, pmode, 0).attributes;
        assert_eq!(attributes(O_CREAT, S_IWRITE), FILE_ATTRIBUTE_NORMAL);
        assert_eq!(attributes(O_CREAT, 0x0100), FILE_ATTRIBUTE_READONLY);
        assert_eq!(attributes(0, 0), FILE_ATTRIBUTE_NORMAL);
    }

    /// The hints are CreateFileA's flags: `_O_TEMPORARY` deletes on close (with DELETE access),
    /// `_O_SHORT_LIVED` is a temporary file's attribute, `_O_SEQUENTIAL` wins over `_O_RANDOM`.
    #[test]
    fn the_hints_are_createfiles_flags() {
        let temporary = plan(O_RDWR | O_CREAT | O_TEMPORARY, S_IWRITE, 0);
        assert_eq!(
            (temporary.access, temporary.attributes),
            (
                GENERIC_READ | GENERIC_WRITE | DELETE,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_DELETE_ON_CLOSE
            )
        );
        let short = plan(O_RDWR | O_CREAT | O_SHORT_LIVED, S_IWRITE, 0);
        assert_eq!(
            short.attributes,
            FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_TEMPORARY
        );
        assert_eq!(
            plan(O_RDONLY | O_SEQUENTIAL | O_RANDOM, 0, 0).attributes,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN
        );
        assert_eq!(
            plan(O_RDONLY | O_RANDOM, 0, 0).attributes,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_RANDOM_ACCESS
        );
    }

    /// The descriptor's flags as spawn's crtfds capture shows them handed to a child: a file read
    /// in binary 0x01, one written appending in text 0xA1, one opened `_O_NOINHERIT` not
    /// inheritable; `_fmode` decides the translation when the flags do not.
    #[test]
    fn the_mode_flags_match_the_capture() {
        let binary = plan(O_RDONLY | O_BINARY, 0, 0);
        assert_eq!((binary.mode, binary.inherit), (0x01, true));
        let appending = plan(O_WRONLY | O_CREAT | O_APPEND | O_TEXT, 0x0180, 0);
        assert_eq!(appending.mode, 0xA1);
        let private = plan(O_RDONLY | O_NOINHERIT, 0, 0);
        assert_eq!(
            (private.mode & FNOINHERIT, private.inherit),
            (FNOINHERIT, false)
        );
        assert_eq!(private.mode & FTEXT, FTEXT, "_fmode 0 is text");
        assert_eq!(plan(O_RDONLY, 0, O_BINARY).mode & FTEXT, 0);
        assert_eq!(plan(O_RDONLY, 0, O_TEXT).mode & FTEXT, FTEXT);
        assert_eq!(plan(O_RDONLY | O_TEXT, 0, O_BINARY).mode & FTEXT, FTEXT);
        assert_eq!(plan(O_RDONLY | O_BINARY | O_TEXT, 0, 0).mode & FTEXT, 0);
    }

    /// `_pipe`'s ends are pipes, in text mode for `_O_TEXT` or `_fmode`'s default, binary for
    /// `_O_BINARY`; inheritable unless `_O_NOINHERIT`, which marks the descriptors too (pipe's crt
    /// capture: the handles' flags 0x1, and 0 with `_O_NOINHERIT`).
    #[test]
    fn the_pipe_flags_follow_the_mode() {
        assert_eq!(pipe_mode(O_TEXT, 0), (FPIPE | FTEXT, true));
        assert_eq!(pipe_mode(O_BINARY, 0), (FPIPE, true));
        assert_eq!(
            pipe_mode(O_BINARY | O_NOINHERIT, 0),
            (FPIPE | FNOINHERIT, false)
        );
        assert_eq!(
            pipe_mode(O_TEXT | O_NOINHERIT, 0),
            (FPIPE | FTEXT | FNOINHERIT, false)
        );
        assert_eq!(pipe_mode(0, 0), (FPIPE | FTEXT, true), "_fmode 0 is text");
        assert_eq!(pipe_mode(0, O_BINARY), (FPIPE, true));
        assert_eq!(pipe_mode(O_TEXT, O_BINARY), (FPIPE | FTEXT, true));
        assert_eq!(pipe_mode(O_TEXT | O_BINARY, 0), (FPIPE, true));
    }
}
