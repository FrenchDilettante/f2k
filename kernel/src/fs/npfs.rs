//! The named-pipe file system's rules (NPFS, `\Device\NamedPipe`): a pipe instance's two ends, its
//! two data queues and their quotas, and what each read, write, peek, flush and close does to them,
//! as Windows 2000's driver answers them. Byte mode only (FILE_PIPE_BYTE_STREAM_*): a read takes
//! whatever bytes are queued, across the writes that queued them.
//!
//! The module decides, the services wait and copy. Every call here runs under the services' lock
//! and neither waits nor touches user memory. A call that cannot finish registers its caller as the
//! queue's waiter and says so ([`ReadOutcome::Wait`], [`WriteStep::Wait`], [`FlushOutcome::Wait`]);
//! a call that lets a waiter go on names it in its [`Wake`]; the service waits and wakes outside
//! the lock, and a woken caller calls again. User bytes pass through the service's kernel buffer a
//! chunk at a time, copied at passive level with the lock dropped: a read moves queued bytes into
//! the buffer it is given, a write is fed its caller's bytes as the queue has room
//! ([`WriteStep::Feed`]). Windows queues the read and write IRPs on the data queue and completes
//! them from whichever call satisfies them; here the woken waiter's own thread finishes its call.
//!
//! One call at a time through an end. An end is one file object (a duplicated or inherited handle
//! shares it), opened for synchronous I/O, whose calls the I/O manager serializes behind its lock:
//! each queue has at most one write in progress, one read and one flush waiting. A second waiter
//! through the same end is refused ([`PipeError::Busy`]).
//!
//! Quotas. The inbound queue (client writes, server reads) has the create's InboundQuota, the
//! outbound one its OutboundQuota; 0 asks for the default, 4096 bytes. Each queued write is charged
//! its bytes plus [`ENTRY_OVERHEAD`], the size of Windows's data entry: the pipe fixture's capture
//! fits 163 1-byte writes in 4096 bytes and 2621 in 65536, 25 bytes each. A write whose charge fits
//! the quota left completes at once. One that does not is queued all the same, pending: a peek
//! counts its bytes and a read takes them, and it completes once all its bytes are queued and the
//! charges of everything still queued, its own included, fit the quota (or everything has been
//! read); MSDN: "the write operation will be completed when a read operation makes more system
//! buffer space available for the pipe". The capture's 10000-byte write into a 4096-byte pipe shows
//! each part: it waits, PeekNamedPipe counts its 10000 bytes, a 1000-byte read gets 1000 of them
//! while it still waits, and it completes once more is read.
//!
//! Storage. No table bounds the entries (2621 fit a 65536-byte quota). Each queue's bytes live in a
//! ring the service lends ([`Queue::new`], at least [`ring_size`] bytes), each write an entry
//! there: a 4-byte length header, then its bytes, as Windows keeps its data entries in pool memory
//! charged to the quota. A header takes less room than an entry is charged, so the entries the
//! quota admits always fit the ring, and the ring's extra header leaves room for a pending write to
//! begin. A pending write's bytes beyond the ring's room stay with its writer, which feeds them as
//! reads free room.

mod pipe;
mod ring;
#[cfg(test)]
mod testkit;
mod writes;

pub use pipe::Pipe;
pub use ring::Queue;
pub use rtl::nt::FilePipePeekBuffer;

use crate::status::{
    NtStatus,
    STATUS_BUFFER_OVERFLOW,
    STATUS_INVALID_PARAMETER,
    STATUS_INVALID_PIPE_STATE,
    STATUS_PIPE_BROKEN,
    STATUS_PIPE_BUSY,
    STATUS_PIPE_CLOSING,
    STATUS_PIPE_LISTENING,
    STATUS_PIPE_NOT_AVAILABLE,
    STATUS_SUCCESS,
};

/// The quota a create's 0 asks for: what the capture's CreatePipe of size 0 holds, the same as
/// size 4096.
pub const DEFAULT_QUOTA: u32 = 4096;

/// What each queued write is charged beyond its bytes: the capture's 163 1-byte writes in 4096
/// bytes and 2621 in 65536 are 25 bytes each.
pub const ENTRY_OVERHEAD: u32 = 24;

/// The bytes an entry's header takes in the ring: its length, little-endian.
const HEADER: usize = 4;

/// FILE_PIPE_PEEK_BUFFER's fixed part, before the data: four ULONGs.
pub const PEEK_HEADER: u32 = 16;

/// A pipe instance's two ends. The server end is the one NtCreateNamedPipeFile makes (CreatePipe's
/// read end), the client end the one a create or open of the name connects (CreatePipe's write
/// end).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Server,
    Client,
}

impl End {
    /// The other end.
    pub fn peer(self) -> End {
        match self {
            End::Server => End::Client,
            End::Client => End::Server,
        }
    }

    /// The queue this end reads: the server the inbound one, the client the outbound one.
    pub fn reads(self) -> Direction {
        match self {
            End::Server => Direction::Inbound,
            End::Client => Direction::Outbound,
        }
    }

    /// The queue this end writes: the server the outbound one, the client the inbound one.
    pub fn writes(self) -> Direction {
        match self {
            End::Server => Direction::Outbound,
            End::Client => Direction::Inbound,
        }
    }
}

/// A pipe's two data queues, named from the server's side as Windows names them: inbound is what
/// the client writes for the server (all an anonymous pipe uses, its write end the client),
/// outbound what the server writes for the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Inbound,
    Outbound,
}

impl Direction {
    fn index(self) -> usize {
        match self {
            Direction::Inbound => 0,
            Direction::Outbound => 1,
        }
    }
}

/// A pipe's state as FILE_PIPE_PEEK_BUFFER's NamedPipeState reports it (FILE_PIPE_*_STATE,
/// ntifs.h), seen from one end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum PipeState {
    /// The server end made, no client yet (FILE_PIPE_LISTENING_STATE).
    Listening = 2,
    /// Both ends open (FILE_PIPE_CONNECTED_STATE): what the capture's peeks report.
    Connected = 3,
    /// The other end closed (FILE_PIPE_CLOSING_STATE): what is queued can still be read.
    Closing = 4,
}

/// Why a call failed, each a status the service returns as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeError {
    /// The writing end is closed and nothing is left to read; a pending write the reading end's
    /// close ended; or a call through an end already closed.
    Broken,
    /// A write once the reading end is closed, even of zero bytes (the capture's 232).
    Closing,
    /// A read, write or flush on a server end no client has opened yet.
    Listening,
    /// A peek on a server end no client has opened yet.
    InvalidState,
    /// A client's open of an instance already connected.
    NotAvailable,
    /// A second call waiting through the same end, which a synchronous file object never makes.
    Busy,
    /// A peek's output buffer shorter than FILE_PIPE_PEEK_BUFFER's header (the capture's
    /// 0xC000000D for 8 bytes).
    InvalidParameter,
}

impl PipeError {
    /// The status the service returns.
    pub fn status(self) -> NtStatus {
        match self {
            PipeError::Broken => STATUS_PIPE_BROKEN,
            PipeError::Closing => STATUS_PIPE_CLOSING,
            PipeError::Listening => STATUS_PIPE_LISTENING,
            PipeError::InvalidState => STATUS_INVALID_PIPE_STATE,
            PipeError::NotAvailable => STATUS_PIPE_NOT_AVAILABLE,
            PipeError::Busy => STATUS_PIPE_BUSY,
            PipeError::InvalidParameter => STATUS_INVALID_PARAMETER,
        }
    }
}

/// A caller that may wait, named by the service (a thread, or its wait block): the module keeps it
/// while the caller waits and hands it back in a [`Wake`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waiter(pub usize);

/// The waiters a call lets go on: the service wakes each once it has dropped the pipe's lock, and
/// each calls again. A waiter named here is no longer registered: its next call registers it anew
/// if it must wait again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wake {
    waiters: [Option<Waiter>; 6],
}

impl Wake {
    /// Add `waiter`, once.
    fn add(&mut self, waiter: Waiter) {
        if self.waiters.contains(&Some(waiter)) {
            return;
        }
        let slot = self
            .waiters
            .iter_mut()
            .find(|slot| slot.is_none())
            .expect("a pipe has at most six waiters");
        *slot = Some(waiter);
    }

    /// Each waiter to wake.
    pub fn iter(&self) -> impl Iterator<Item = Waiter> + '_ {
        self.waiters.iter().flatten().copied()
    }

    /// Whether there is nobody to wake.
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }
}

/// A call's outcome, and whom it lets go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub struct Answer<T> {
    pub outcome: T,
    pub wake: Wake,
}

impl<T> Answer<T> {
    fn new(outcome: T, wake: Wake) -> Answer<T> {
        Answer { outcome, wake }
    }

    fn alone(outcome: T) -> Answer<T> {
        Answer::new(outcome, Wake::default())
    }
}

/// What a read did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    /// This many bytes were moved into the buffer, from the front of the queue: the read completes
    /// with STATUS_SUCCESS and the count. Zero for a zero-length buffer while data is queued (it
    /// stays queued), and for a continuation that found nothing more.
    Moved(u32),
    /// Nothing to read yet, the writing end open: the reader is registered. Wait to be woken (or
    /// cancel with [`Pipe::cancel_read`]), then read again.
    Wait,
    /// The read fails with the error's status, nothing moved.
    Failed(PipeError),
}

/// A write in progress, as its writer names it to [`Pipe::feed`] and [`Pipe::cancel_write`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteTicket {
    direction: Direction,
    serial: u32,
}

/// Where a write stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteStep {
    /// Copy the caller's bytes from `offset` into a kernel buffer, at most `room` of them (and at
    /// most a chunk), and feed them ([`Pipe::feed`]).
    Feed {
        ticket: WriteTicket,
        offset: u32,
        room: u32,
    },
    /// The write waits: for room in the queue, or for its charge to fit the quota. Wait to be
    /// woken (or cancel with [`Pipe::cancel_write`]), then ask again with an empty
    /// [`Pipe::feed`].
    Wait(WriteTicket),
    /// The write is complete: STATUS_SUCCESS, this many bytes written (all of them).
    Done(u32),
    /// The write fails with the error's status, nothing written.
    Failed(PipeError),
}

/// What a flush did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlushOutcome {
    /// Nothing this end wrote is left unread: STATUS_SUCCESS.
    Done,
    /// The reader has yet to read what this end wrote: the flush is registered. Wait to be woken
    /// (or cancel with [`Pipe::cancel_flush`]), then flush again.
    Wait,
    /// The flush fails with the error's status.
    Failed(PipeError),
}

/// What a peek found: the header to write, and how many bytes it copied after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Peeked {
    pub header: FilePipePeekBuffer,
    pub copied: u32,
}

impl Peeked {
    /// The peek's status for an output buffer with `data_room` bytes after the header: success
    /// when every byte a read could take fits, STATUS_BUFFER_OVERFLOW (a warning: the header and
    /// the bytes that fit are written, and the I/O status reports them) when some do not, as the
    /// capture's header-only buffer shows over 13 queued bytes.
    pub fn status(&self, data_room: u32) -> NtStatus {
        if data_room < self.header.read_data_available {
            STATUS_BUFFER_OVERFLOW
        } else {
            STATUS_SUCCESS
        }
    }
}

/// The room for data in a peek's output buffer of `out_len` bytes, after FILE_PIPE_PEEK_BUFFER's
/// header; a buffer shorter than the header is refused before anything is written.
pub fn peek_data_room(out_len: u32) -> Result<u32, PipeError> {
    out_len
        .checked_sub(PEEK_HEADER)
        .ok_or(PipeError::InvalidParameter)
}

/// The quota a create's InboundQuota or OutboundQuota gives: its own, or the default for 0.
pub fn resolve_quota(quota: u32) -> u32 {
    if quota == 0 {
        DEFAULT_QUOTA
    } else {
        quota
    }
}

/// The ring a queue of `quota` (as the create passes it, 0 for the default) needs: the quota and
/// one entry header; none when that is past the address space.
pub fn ring_size(quota: u32) -> Option<usize> {
    usize::try_from(resolve_quota(quota))
        .ok()?
        .checked_add(HEADER)
}
