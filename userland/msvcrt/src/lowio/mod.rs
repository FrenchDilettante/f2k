//! The descriptor layer: the C runtime's file descriptors over Win32 handles, and their text mode.
//!
//! A table of 2048 descriptors, each a handle and its flags. Descriptors 0, 1 and 2 are the
//! standard handles when the DLL is loaded (one that is missing still counts as open, a device), so
//! the first a program opens is 3. As fd's capture pins it:
//!
//! - `_open_osfhandle` takes the lowest free descriptor, text mode only with `_O_TEXT` (so its
//!   flags 0 are binary), and refuses a handle whose type is unknown (EBADF); a read-only flag does
//!   not stop writes.
//! - A descriptor that is not open, or out of range, is EBADF (`_get_osfhandle(-1)`, `_dup(77)`,
//!   `_dup2(fd, 5000)`).
//! - A child the _spawn family starts is handed the open descriptors (but those opened
//!   `_O_NOINHERIT`) in STARTUPINFO's C runtime block ([`inheritance_length`]); its start-up takes
//!   them, then the standard handles for those of 0 to 2 it was not handed.
//!
//! The file operations — `_open`, `_close`, `_dup` and `_dup2`, `_setmode`, `_pipe`, and the
//! reads, writes and seeks with the text mode's translation — are in the [`files`] submodule.

use core::sync::atomic::{AtomicI32, Ordering::Relaxed};

// GetFileType's answers.
use rtl::file::{FILE_TYPE_CHAR, FILE_TYPE_PIPE, FILE_TYPE_UNKNOWN};
use rtl::sync::Locked;

use crate::kernel32;
use crate::thread::{self, set_errno, Held, Lock, EBADF, EMFILE};

/// The descriptors the table holds.
pub const DESCRIPTORS: usize = 2048;

/// A descriptor's flags.
const FOPEN: u8 = 0x01;
const FEOF: u8 = 0x02;
/// A text-mode read's raw bytes started with an LF (the CR before it dropped by the read before,
/// which stopped at it): ftell counts that CR.
const FCRLF: u8 = 0x04;
const FPIPE: u8 = 0x08;
const FNOINHERIT: u8 = 0x10;
const FAPPEND: u8 = 0x20;
const FDEV: u8 = 0x40;
const FTEXT: u8 = 0x80;

/// fcntl.h's flags `_open`, `_open_osfhandle` and `_setmode` take: the access (the low two bits),
/// appending, the creation's and the translation's.
pub const O_RDONLY: i32 = 0x0000;
pub const O_WRONLY: i32 = 0x0001;
pub const O_RDWR: i32 = 0x0002;
const O_ACCESS: i32 = 0x0003;
pub const O_APPEND: i32 = 0x0008;
pub const O_RANDOM: i32 = 0x0010;
pub const O_SEQUENTIAL: i32 = 0x0020;
pub const O_TEMPORARY: i32 = 0x0040;
pub const O_NOINHERIT: i32 = 0x0080;
pub const O_CREAT: i32 = 0x0100;
pub const O_TRUNC: i32 = 0x0200;
pub const O_EXCL: i32 = 0x0400;
pub const O_SHORT_LIVED: i32 = 0x1000;
pub const O_TEXT: i32 = 0x4000;
pub const O_BINARY: i32 = 0x8000;

/// sys/stat.h's read and write permissions: a file `_open` creates without the write one is
/// read-only.
pub const S_IREAD: i32 = 0x0100;
pub const S_IWRITE: i32 = 0x0080;

/// The standard handles' ids, descriptors 0 to 2's.
const STANDARD: [u32; 3] = [-10i32 as u32, -11i32 as u32, -12i32 as u32];

/// Ctrl-Z: a text file's end.
const CTRL_Z: u8 = 0x1A;

mod files;

pub use files::{
    close,
    dup,
    dup2,
    get_osfhandle,
    isatty,
    open_file,
    pipe,
    pipe_export,
    read,
    read_export,
    seek,
    setmode,
    tell,
    write,
    write_export,
};

/// One descriptor.
#[derive(Clone, Copy)]
struct Descriptor {
    handle: usize,
    flags: u8,
    /// A pipe's or device's byte read ahead by a CR at a read's end (none: 0x100).
    ahead: u16,
    /// The ticket of the [`Reservation`] holding the descriptor (none: 0).
    ticket: u32,
}

const CLOSED: Descriptor = Descriptor {
    handle: usize::MAX,
    flags: 0,
    ahead: 0x100,
    ticket: 0,
};

impl Descriptor {
    /// A descriptor open over `handle` with the mode `flags` (FOPEN added), nothing read ahead.
    const fn open(handle: usize, flags: u8) -> Descriptor {
        Descriptor {
            handle,
            flags: flags | FOPEN,
            ..CLOSED
        }
    }

    fn is_open(&self) -> bool {
        self.flags & FOPEN != 0
    }

    /// Neither open nor reserved: an open may take it.
    fn is_free(&self) -> bool {
        !self.is_open() && self.ticket == 0
    }
}

/// The descriptor table: the descriptors, and the last reservation's ticket.
struct Table {
    entries: [Descriptor; DESCRIPTORS],
    tickets: u32,
}

impl Table {
    /// The lowest free descriptor.
    fn lowest_free(&self) -> Option<usize> {
        self.entries.iter().position(Descriptor::is_free)
    }

    /// Descriptor `fd` reserved (closed, held by a new ticket): the ticket.
    fn reserve(&mut self, fd: usize) -> u32 {
        self.tickets = self.tickets.wrapping_add(1).max(1);
        self.entries[fd] = Descriptor {
            ticket: self.tickets,
            ..CLOSED
        };
        self.tickets
    }

    /// `descriptor` stored on the lowest free descriptor: which one, or none when every one is
    /// open or reserved.
    fn place(&mut self, descriptor: Descriptor) -> Option<usize> {
        let fd = self.lowest_free()?;
        self.entries[fd] = descriptor;
        Some(fd)
    }
}

/// The descriptor table, behind its lock (Windows 2000's msvcrt has one for its descriptor
/// table). The lock is held only to copy or change entries, never across a kernel32 call that can
/// wait: across those, each descriptor has its own lock ([`IO`]), and a descriptor being opened or
/// closed is held by a [`Reservation`].
static TABLE: Locked<Table, Lock> = Locked::new(
    Lock::new(),
    Table {
        entries: [CLOSED; DESCRIPTORS],
        tickets: 0,
    },
);

/// Each descriptor's own lock (Windows 2000's `_lock_fh`): held across its reads, writes and
/// seeks, its close, and the duplicating of its handle, so that one descriptor's operations come
/// one at a time; a thread waiting on one (stdin, reading the console) keeps no other descriptor
/// from the rest. Two are taken in ascending order (`_dup2`); the table's lock is taken inside.
static IO: [Lock; DESCRIPTORS] = [const { Lock::new() }; DESCRIPTORS];

/// __set_app_type's value: 1 for a console program (whose descriptors 0 to 2 keep the standard
/// handles in step), 2 for a GUI one, 0 before the program says.
static APP_TYPE: AtomicI32 = AtomicI32::new(0);

/// __set_app_type's work: the program's kind.
pub fn set_app_type(kind: i32) {
    APP_TYPE.store(kind, Relaxed);
}

/// Whether the program said it is a console program (__set_app_type's 1).
pub fn console_program() -> bool {
    APP_TYPE.load(Relaxed) == 1
}

/// `f` run over the descriptor table under its lock. `f` must not reach the table again (through
/// this function or a helper built on it): the lock refuses that with a panic.
fn with_table<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    TABLE.with(f)
}

/// Descriptor `fd`'s own lock taken, for the guard's life; none for a descriptor out of range.
fn hold(fd: i32) -> Option<Held<'static>> {
    let fd = usize::try_from(fd).ok()?;
    IO.get(fd).map(Lock::hold)
}

/// `body` run with descriptor `fd`'s own lock taken (none for a descriptor out of range), let go
/// when `body` returns or when an exception unwinds out of it: for the reads and writes that touch
/// the caller's buffer under the lock.
fn holding<R>(fd: i32, body: impl FnOnce() -> R) -> R {
    match usize::try_from(fd).ok().and_then(|fd| IO.get(fd)) {
        Some(lock) => lock.holding(body),
        None => body(),
    }
}

/// Descriptor `fd`'s entry, a copy, open or not; none when `fd` is out of range.
fn descriptor(fd: i32) -> Option<Descriptor> {
    let fd = usize::try_from(fd).ok()?;
    with_table(|table| table.entries.get(fd).copied())
}

/// The errno and `_doserrno` of a descriptor that is not open: EBADF.
fn not_open() {
    set_errno(EBADF);
    thread::set_doserrno(0);
}

/// The errno and `_doserrno` when no descriptor is free: EMFILE.
fn none_free() {
    set_errno(EMFILE);
    thread::set_doserrno(0);
}

/// The open descriptor `fd`'s entry, a copy, or none (errno EBADF).
fn open(fd: i32) -> Option<Descriptor> {
    let entry = descriptor(fd).filter(Descriptor::is_open);
    if entry.is_none() {
        not_open();
    }
    entry
}

/// Descriptor `fd` (in range) set to `descriptor`.
fn store(fd: usize, descriptor: Descriptor) {
    with_table(|table| table.entries[fd] = descriptor);
}

/// A descriptor opened over `handle` as a character device, for the host tests that need
/// `is_device` to answer yes (this module's own test apart, the only other way onto the table).
/// Pick an `fd` no other test uses and close it again with [`close_test_descriptor`].
#[cfg(test)]
pub(crate) fn open_test_device(fd: usize, handle: usize) {
    store(fd, Descriptor::open(handle, FDEV));
}

/// A test descriptor closed again ([`open_test_device`]'s reverse).
#[cfg(test)]
pub(crate) fn close_test_descriptor(fd: usize) {
    store(fd, CLOSED);
}

/// Descriptor `fd`'s entry changed by `change`, if it is still open over `handle`. A caller that
/// copied the entry and let the table's lock go (for a kernel32 call that can block, so that one
/// thread waiting on the console does not stop another's output) writes back what changed only
/// when no other thread closed or reused the descriptor meanwhile. What `change` answers, or none.
fn update<R>(fd: i32, handle: usize, change: impl FnOnce(&mut Descriptor) -> R) -> Option<R> {
    let fd = usize::try_from(fd).ok()?;
    with_table(|table| {
        table
            .entries
            .get_mut(fd)
            .filter(|entry| entry.is_open() && entry.handle == handle)
            .map(change)
    })
}

/// A descriptor held while an open or a close is under way: kernel32 opens or closes its handle
/// without the table's lock, and meanwhile the descriptor reads as closed and no other open takes
/// it. Dropped, the descriptor is free again (unless `_dup2` took it meanwhile).
struct Reservation {
    fd: usize,
    ticket: u32,
}

impl Reservation {
    /// The lowest free descriptor, reserved; none (errno EMFILE) when every one is open or
    /// reserved.
    fn lowest() -> Option<Reservation> {
        let reserved = with_table(|table| {
            let fd = table.lowest_free()?;
            let ticket = table.reserve(fd);
            Some(Reservation { fd, ticket })
        });
        if reserved.is_none() {
            none_free();
        }
        reserved
    }

    /// The open descriptor `fd` reserved for its close, and the handle the close is to close: none
    /// when descriptor 1 and 2 share it and the other stays open (it keeps the handle). None
    /// (errno EBADF) when `fd` is not open.
    fn closing(fd: i32) -> Option<(Reservation, Option<usize>)> {
        let reserved = usize::try_from(fd).ok().and_then(|fd| {
            with_table(|table| {
                let entry = *table.entries.get(fd).filter(|entry| entry.is_open())?;
                let shared = (fd == 1 || fd == 2) && {
                    let other = table.entries[3 - fd];
                    other.is_open() && other.handle == entry.handle
                };
                let ticket = table.reserve(fd);
                Some((
                    Reservation { fd, ticket },
                    (!shared).then_some(entry.handle),
                ))
            })
        });
        if reserved.is_none() {
            not_open();
        }
        reserved
    }

    /// The reserved descriptor made `descriptor`: which one it is. `_dup2` may have taken it
    /// meanwhile (a reserved descriptor is not open): then the lowest free one serves instead, or
    /// none when there is none (the caller's errno EMFILE).
    fn fill(self, descriptor: Descriptor) -> Option<usize> {
        let (fd, ticket) = (self.fd, self.ticket);
        core::mem::forget(self);
        let placed = with_table(|table| {
            if table.entries[fd].ticket == ticket {
                table.entries[fd] = descriptor;
                Some(fd)
            } else {
                table.place(descriptor)
            }
        });
        if let Some(fd) = placed {
            follow_standard(fd, descriptor.handle);
        }
        placed
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        with_table(|table| {
            let entry = &mut table.entries[self.fd];
            if entry.ticket == self.ticket {
                *entry = CLOSED;
            }
        });
    }
}

/// The descriptors up to the last one open: those a child inherits.
fn inherited_count(table: &[Descriptor]) -> usize {
    table
        .iter()
        .rposition(Descriptor::is_open)
        .map_or(0, |last| last + 1)
}

/// The flags a handle's type gives a descriptor.
fn type_flags(kind: u32) -> u8 {
    match kind {
        FILE_TYPE_CHAR => FDEV,
        FILE_TYPE_PIPE => FPIPE,
        _ => 0,
    }
}

/// The descriptors a parent hands its child, as the C runtime passes them in STARTUPINFO's
/// cbReserved2 and lpReserved2 (MSDN: "reserved for use by the C run-time"): a dword, the count;
/// then each descriptor's flags, a byte (zero for one not handed on); then each one's handle, a
/// dword (INVALID_HANDLE_VALUE for none). Its length for `count` descriptors.
pub const fn inheritance_length(count: usize) -> usize {
    4 + 5 * count
}

/// The block for `descriptors` (each its flags and handle) into `out`, of its
/// [`inheritance_length`].
pub fn encode_inheritance(descriptors: impl ExactSizeIterator<Item = (u8, u32)>, out: &mut [u8]) {
    let count = descriptors.len();
    out[..4].copy_from_slice(&(count as u32).to_le_bytes());
    for (at, (flags, handle)) in descriptors.enumerate() {
        out[4 + at] = flags;
        let handle_at = 4 + count + 4 * at;
        out[handle_at..handle_at + 4].copy_from_slice(&handle.to_le_bytes());
    }
}

/// The descriptors a block hands on, each its flags and handle, in descriptor order: as many as
/// its count says and its length holds.
pub fn decode_inheritance(block: &[u8]) -> impl Iterator<Item = (u8, u32)> + '_ {
    let count = block
        .get(..4)
        .map_or(0, |count| {
            u32::from_le_bytes(count.try_into().unwrap()) as usize
        })
        .min(block.len().saturating_sub(4) / 5);
    (0..count).map(move |at| {
        let handle_at = 4 + count + 4 * at;
        let handle = u32::from_le_bytes(block[handle_at..handle_at + 4].try_into().unwrap());
        (block[4 + at], handle)
    })
}

/// The descriptors a child inherits (see [`inheritance_length`]): up to the last one open, each
/// open one's flags and handle unless it was opened `_O_NOINHERIT` (then none, as a closed one).
pub struct Inheritance<'a>(&'a [Descriptor]);

impl Inheritance<'_> {
    /// The block's length.
    pub fn length(&self) -> usize {
        inheritance_length(self.0.len())
    }

    /// The block into `out`, of [`Inheritance::length`].
    pub fn write(&self, out: &mut [u8]) {
        let descriptors = self.0.iter().map(|entry| {
            if entry.is_open() && entry.flags & FNOINHERIT == 0 {
                (entry.flags, entry.handle as u32)
            } else {
                (0, u32::MAX)
            }
        });
        encode_inheritance(descriptors, out);
    }
}

/// `body` run over the descriptors a child inherits, with the descriptor table held still: no
/// descriptor opens or starts closing until `body` returns, so a child created inside it gets
/// handles that are still open. `body` must not reach the descriptors itself (the table's lock
/// refuses that with a panic).
pub fn with_inheritance<R>(body: impl FnOnce(Inheritance<'_>) -> R) -> R {
    with_table(|table| {
        let count = inherited_count(&table.entries);
        body(Inheritance(&table.entries[..count]))
    })
}

/// The descriptors the parent handed on (STARTUPINFO's C runtime block): each open one whose
/// handle is valid and of a known type takes its descriptor, flags and all.
fn take_inherited() {
    let info = kernel32::startup_info();
    if info.reserved2.is_null() || info.reserved2_length < 4 {
        return;
    }
    // SAFETY: the block the parent's C runtime made, cbReserved2 bytes at lpReserved2 (kernel32
    // copied it into the process parameters, for the process's whole life).
    let block =
        unsafe { core::slice::from_raw_parts(info.reserved2, usize::from(info.reserved2_length)) };
    for (fd, (flags, handle)) in decode_inheritance(block).enumerate().take(DESCRIPTORS) {
        let handle = handle as usize;
        if flags & FOPEN == 0 || handle == 0 || handle as u32 == u32::MAX {
            continue;
        }
        if kernel32::file_type(handle) == FILE_TYPE_UNKNOWN {
            continue;
        }
        store(fd, Descriptor::open(handle, flags));
    }
}

/// The DLL's process attach: the descriptors the parent handed on, then those of 0 to 2 it did
/// not over the standard handles, in text mode.
pub fn initialize() {
    take_inherited();
    for (fd, &which) in STANDARD.iter().enumerate() {
        if descriptor(fd as i32).is_some_and(|entry| entry.is_open()) {
            continue;
        }
        let handle = kernel32::std_handle(which);
        let kind = if handle != 0 && handle != usize::MAX {
            kernel32::file_type(handle)
        } else {
            FILE_TYPE_UNKNOWN
        };
        let kind = if kind == FILE_TYPE_UNKNOWN {
            FDEV
        } else {
            type_flags(kind)
        };
        store(fd, Descriptor::open(handle, FTEXT | kind));
    }
}

/// Whether `fd` is open (errno untouched either way).
pub fn is_open(fd: i32) -> bool {
    descriptor(fd).is_some_and(|entry| entry.is_open())
}

/// Whether `fd` is a character device (the console).
pub fn is_device(fd: i32) -> bool {
    descriptor(fd).is_some_and(|entry| entry.flags & (FOPEN | FDEV) == FOPEN | FDEV)
}

/// Whether `fd` is open in text mode.
pub fn is_text(fd: i32) -> bool {
    descriptor(fd).is_some_and(|entry| entry.flags & (FOPEN | FTEXT) == FOPEN | FTEXT)
}

/// Whether `fd` is open in text mode and its reads stopped at a Ctrl-Z (the file's end, until a
/// seek clears it).
pub fn stopped_at_ctrl_z(fd: i32) -> bool {
    let wanted = FOPEN | FTEXT | FEOF;
    descriptor(fd).is_some_and(|entry| entry.flags & wanted == wanted)
}

/// Whether `fd`'s last text-mode read started with an LF whose CR the read before it dropped
/// (FCRLF): that read took one byte more from the file than it handed back.
pub fn read_after_cr(fd: i32) -> bool {
    descriptor(fd).is_some_and(|entry| entry.flags & (FOPEN | FCRLF) == FOPEN | FCRLF)
}

/// A standard descriptor's new handle (0 once it is closed) made the standard handle too, in a
/// console program.
fn follow_standard(fd: usize, handle: usize) {
    if fd < 3 && APP_TYPE.load(Relaxed) == 1 {
        let _ = kernel32::set_std_handle(STANDARD[fd], handle);
    }
}

/// `descriptor` made a new descriptor over a handle the C runtime opened (or duplicated) on the
/// `reservation`: the descriptor's number, or -1 with EMFILE, the handle closed, when none is
/// left.
fn install(reservation: Reservation, descriptor: Descriptor) -> i32 {
    match reservation.fill(descriptor) {
        Some(fd) => fd as i32,
        None => {
            let _ = kernel32::close_handle(descriptor.handle);
            none_free();
            -1
        }
    }
}

/// _open_osfhandle: a descriptor over `handle`, its mode from `flags` (`_O_TEXT`, `_O_APPEND`,
/// `_O_NOINHERIT`); -1 with EBADF for a handle of unknown type, EMFILE when none is free.
#[unsafe(export_name = "f2k_export__open_osfhandle")]
pub extern "C" fn open_osfhandle(handle: usize, flags: i32) -> i32 {
    let kind = kernel32::file_type(handle);
    if kind == FILE_TYPE_UNKNOWN {
        let error = kernel32::last_error();
        set_errno(EBADF);
        thread::set_doserrno(error);
        return -1;
    }
    let mut mode = type_flags(kind);
    if flags & O_TEXT != 0 {
        mode |= FTEXT;
    }
    if flags & O_APPEND != 0 {
        mode |= FAPPEND;
    }
    if flags & O_NOINHERIT != 0 {
        mode |= FNOINHERIT;
    }
    // The handle is the caller's: on no free descriptor, it stays open.
    match with_table(|table| table.place(Descriptor::open(handle, mode))) {
        Some(fd) => {
            follow_standard(fd, handle);
            fd as i32
        }
        None => {
            none_free();
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reserved descriptor reads as closed but is not free: the next open takes the one after
    /// it; dropped, it is free again. One that `_dup2` took meanwhile is filled elsewhere, and its
    /// reservation's drop leaves it alone. (With the test helpers above, the only ways onto the
    /// table.)
    #[test]
    fn a_reservation_holds_its_descriptor() {
        let first = Reservation::lowest().expect("a free descriptor");
        assert!(descriptor(first.fd as i32).is_some_and(|entry| !entry.is_open()));
        let second = Reservation::lowest().expect("a free descriptor");
        assert_eq!(second.fd, first.fd + 1);
        let (first_fd, second_fd) = (first.fd, second.fd);
        drop(first);
        let again = Reservation::lowest().expect("a free descriptor");
        assert_eq!(again.fd, first_fd);

        // `_dup2` takes the reserved descriptor: the open lands on the lowest free one instead.
        store(again.fd, Descriptor::open(0x44, FTEXT));
        let placed = again.fill(Descriptor::open(0x48, 0));
        assert_eq!(placed, Some(second_fd + 1));
        drop(second);
        assert_eq!(
            descriptor(first_fd as i32).map(|entry| entry.handle),
            Some(0x44)
        );
        assert!(descriptor(second_fd as i32).is_some_and(|entry| entry.is_free()));
        for fd in [first_fd, second_fd + 1] {
            store(fd, CLOSED);
        }
    }
}
