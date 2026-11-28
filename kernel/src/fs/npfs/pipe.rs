//! A pipe instance: its two ends' states and the calls through them.

use super::{
    Answer,
    Direction,
    End,
    FilePipePeekBuffer,
    FlushOutcome,
    Peeked,
    PipeError,
    PipeState,
    Queue,
    ReadOutcome,
    Waiter,
    Wake,
    WriteStep,
    WriteTicket,
};

/// An end's life: the client's begins when it connects, each ends at its cleanup (its file
/// object's last handle closed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndState {
    NotConnected,
    Open,
    Closed,
}

/// One pipe instance: its two ends and its two queues. The service keeps it under its lock, calls
/// in with that lock held, and waits and copies outside it.
pub struct Pipe<S> {
    queues: [Queue<S>; 2],
    server: EndState,
    client: EndState,
}

impl<S: AsRef<[u8]> + AsMut<[u8]>> Pipe<S> {
    /// A new instance, its server end open and listening: NtCreateNamedPipeFile's, with its two
    /// queues.
    pub fn new(mut inbound: Queue<S>, mut outbound: Queue<S>) -> Pipe<S> {
        inbound.direction = Direction::Inbound;
        outbound.direction = Direction::Outbound;
        Pipe {
            queues: [inbound, outbound],
            server: EndState::Open,
            client: EndState::NotConnected,
        }
    }

    /// A client's create or open of the pipe's name: it connects the listening instance. One
    /// already connected (or whose server is gone) is not available, as Windows answers an open of
    /// a busy instance.
    pub fn connect(&mut self) -> Result<(), PipeError> {
        if self.server != EndState::Open || self.client != EndState::NotConnected {
            return Err(PipeError::NotAvailable);
        }
        self.client = EndState::Open;
        Ok(())
    }

    /// The queue of `direction`.
    pub fn queue(&self, direction: Direction) -> &Queue<S> {
        &self.queues[direction.index()]
    }

    fn queue_mut(&mut self, direction: Direction) -> &mut Queue<S> {
        &mut self.queues[direction.index()]
    }

    fn end_state(&self, end: End) -> EndState {
        match end {
            End::Server => self.server,
            End::Client => self.client,
        }
    }

    fn end_state_mut(&mut self, end: End) -> &mut EndState {
        match end {
            End::Server => &mut self.server,
            End::Client => &mut self.client,
        }
    }

    /// The pipe's state seen from `end`.
    pub fn state(&self, end: End) -> PipeState {
        match self.end_state(end.peer()) {
            EndState::NotConnected => PipeState::Listening,
            EndState::Open => PipeState::Connected,
            EndState::Closed => PipeState::Closing,
        }
    }

    /// Whether both ends are gone (or the server went before any client came): the instance goes
    /// with its last reference.
    pub fn is_unused(&self) -> bool {
        self.server == EndState::Closed && self.client != EndState::Open
    }

    /// Whether a call can go through `end`: refused through an end already closed (only a call
    /// woken by its own end's close comes back to one), and on a server no client has opened yet.
    fn usable(&self, end: End) -> Result<(), PipeError> {
        if self.end_state(end) == EndState::Closed {
            Err(PipeError::Broken)
        } else if self.state(end) == PipeState::Listening {
            Err(PipeError::Listening)
        } else {
            Ok(())
        }
    }

    /// Whether the end that writes `end`'s read queue is gone.
    fn writer_gone(&self, end: End) -> bool {
        self.end_state(end.peer()) == EndState::Closed
    }

    /// A read through `end` into `dst` (a chunk of the caller's buffer). The first chunk names its
    /// `waiter`: it takes what is queued, at least a byte, or waits for some, or fails
    /// STATUS_PIPE_BROKEN once the writing end is closed and the queue drained (the capture: the
    /// data left, then 109, and a waiting read 109 when the write end closes). A zero-length read
    /// completes at once while anything is queued, else waits (the capture's zero-byte read on the
    /// empty pipe, woken by a write, moving nothing). Later chunks pass no waiter: they take what
    /// more is there, never waiting or failing.
    pub fn read(
        &mut self,
        end: End,
        dst: &mut [u8],
        waiter: Option<Waiter>,
    ) -> Answer<ReadOutcome> {
        let Some(waiter) = waiter else {
            if self.usable(end).is_err() {
                return Answer::alone(ReadOutcome::Moved(0));
            }
            let mut wake = Wake::default();
            let queue = self.queue_mut(end.reads());
            let moved = queue.take(dst);
            if moved > 0 {
                queue.settle(&mut wake);
            }
            return Answer::new(ReadOutcome::Moved(moved), wake);
        };
        if let Err(error) = self.usable(end) {
            self.cancel_read(end, waiter);
            return Answer::alone(ReadOutcome::Failed(error));
        }
        let writer_gone = self.writer_gone(end);
        let mut wake = Wake::default();
        let queue = self.queue_mut(end.reads());
        let outcome = if dst.is_empty() {
            if queue.available() > 0 {
                ReadOutcome::Moved(0)
            } else if writer_gone {
                ReadOutcome::Failed(PipeError::Broken)
            } else {
                ReadOutcome::Wait
            }
        } else {
            let moved = queue.take(dst);
            if moved > 0 {
                queue.settle(&mut wake);
                ReadOutcome::Moved(moved)
            } else if queue.available() == 0 && writer_gone {
                ReadOutcome::Failed(PipeError::Broken)
            } else {
                // Nothing queued, or a write's bytes still on their way from its writer.
                ReadOutcome::Wait
            }
        };
        let outcome = match (outcome, queue.reader) {
            (ReadOutcome::Wait, Some(other)) if other != waiter => {
                ReadOutcome::Failed(PipeError::Busy)
            }
            (ReadOutcome::Wait, _) => {
                queue.reader = Some(waiter);
                ReadOutcome::Wait
            }
            (outcome, reader) => {
                if reader == Some(waiter) {
                    queue.reader = None;
                }
                outcome
            }
        };
        Answer::new(outcome, wake)
    }

    /// A read's wait ended without its wake (its thread terminated, or an alert): the reader is
    /// forgotten and the pipe left as it was, as the capture's terminated reader leaves it.
    pub fn cancel_read(&mut self, end: End, waiter: Waiter) {
        let queue = self.queue_mut(end.reads());
        if queue.reader == Some(waiter) {
            queue.reader = None;
        }
    }

    /// A write of `len` bytes through `end`, by `waiter`. With the reading end closed it fails
    /// STATUS_PIPE_CLOSING, even for zero bytes (the capture's 232); otherwise a zero-length write
    /// completes at once, queueing nothing (the capture's peek after it shows nothing, and a
    /// zero-byte read still waits), and any other is queued, its first step returned.
    pub fn write(&mut self, end: End, len: u32, waiter: Waiter) -> Answer<WriteStep> {
        if let Err(error) = self.usable(end) {
            return Answer::alone(WriteStep::Failed(error));
        }
        if self.end_state(end.peer()) == EndState::Closed {
            return Answer::alone(WriteStep::Failed(PipeError::Closing));
        }
        if len == 0 {
            return Answer::alone(WriteStep::Done(0));
        }
        Answer::alone(self.queue_mut(end.writes()).begin(len, waiter))
    }

    /// Feed the write `ticket` the caller's next bytes (as [`WriteStep::Feed`] asked: from its
    /// offset, at most its room), or nothing to ask where it stands once woken. Bytes fed wake a
    /// waiting reader.
    pub fn feed(&mut self, ticket: WriteTicket, bytes: &[u8]) -> Answer<WriteStep> {
        let mut wake = Wake::default();
        let step = self
            .queue_mut(ticket.direction)
            .feed(ticket.serial, bytes, &mut wake);
        Answer::new(step, wake)
    }

    /// A write's wait ended without its wake (its thread terminated), or its copy failed: the
    /// write leaves nothing behind, its bytes not yet read included, as the capture's terminated
    /// writer leaves an empty pipe. A write another call already completed keeps its bytes queued.
    pub fn cancel_write(&mut self, ticket: WriteTicket) -> Wake {
        let mut wake = Wake::default();
        self.queue_mut(ticket.direction)
            .cancel_write(ticket.serial, &mut wake);
        wake
    }

    /// A flush through `end`: done once nothing it wrote is left unread (at once with nothing
    /// queued, as the capture shows), or once the reading end is closed (the capture's flush after
    /// the read end's close succeeds); otherwise it waits for the reader to drain the queue, as
    /// MSDN's FlushFileBuffers does on a pipe.
    pub fn flush(&mut self, end: End, waiter: Waiter) -> Answer<FlushOutcome> {
        if let Err(error) = self.usable(end) {
            self.cancel_flush(end, waiter);
            return Answer::alone(FlushOutcome::Failed(error));
        }
        let reader_gone = self.end_state(end.peer()) == EndState::Closed;
        let queue = self.queue_mut(end.writes());
        let outcome = if reader_gone || queue.available() == 0 {
            if queue.drain == Some(waiter) {
                queue.drain = None;
            }
            FlushOutcome::Done
        } else {
            match queue.drain {
                Some(other) if other != waiter => FlushOutcome::Failed(PipeError::Busy),
                _ => {
                    queue.drain = Some(waiter);
                    FlushOutcome::Wait
                }
            }
        };
        Answer::alone(outcome)
    }

    /// A flush's wait ended without its wake: the flush is forgotten.
    pub fn cancel_flush(&mut self, end: End, waiter: Waiter) {
        let queue = self.queue_mut(end.writes());
        if queue.drain == Some(waiter) {
            queue.drain = None;
        }
    }

    /// FSCTL_PIPE_PEEK through `end`: the header for the queue it reads, and the unread bytes from
    /// `skip` in copied into `dst` unconsumed (the capture's read after a peek gets the same
    /// bytes). A service copying through a small buffer peeks chunk by chunk, `skip` the bytes
    /// already copied: only this end reads the queue and its calls are serialized, so what it
    /// peeked stays put. The header counts every queued byte, a pending write's included (the
    /// capture's 10000 while the writer waits), and reports the pipe connected, or closing once the
    /// other end is closed; with that end closed and the queue drained the peek fails
    /// STATUS_PIPE_BROKEN (the capture's 109). FILE_READ_DATA on the handle is the service's check
    /// (the capture's write end gets 0xC0000022), as is the buffer's length ([`peek_data_room`]).
    pub fn peek(&self, end: End, skip: u32, dst: &mut [u8]) -> Result<Peeked, PipeError> {
        self.usable(end).map_err(|error| match error {
            PipeError::Listening => PipeError::InvalidState,
            error => error,
        })?;
        let queue = self.queue(end.reads());
        let available = queue.available();
        if available == 0 && self.writer_gone(end) {
            return Err(PipeError::Broken);
        }
        Ok(Peeked {
            header: FilePipePeekBuffer {
                named_pipe_state: self.state(end) as u32,
                read_data_available: available,
                number_of_messages: 0,
                message_length: 0,
            },
            copied: queue.peek(skip, dst),
        })
    }

    /// `end`'s cleanup, at its file object's last handle: the end closes, and the waiters this
    /// leaves nothing to wait for are woken. The queue it read goes (nobody can read it): a pending
    /// write into it fails STATUS_PIPE_BROKEN, and a later write STATUS_PIPE_CLOSING. The queue it
    /// wrote stays for the other end to read, then STATUS_PIPE_BROKEN.
    pub fn cleanup(&mut self, end: End) -> Wake {
        let mut wake = Wake::default();
        if self.end_state(end) != EndState::Open {
            return wake;
        }
        *self.end_state_mut(end) = EndState::Closed;
        self.queue_mut(end.reads()).reader_closed(&mut wake);
        self.queue_mut(end.writes()).writer_closed(&mut wake);
        wake
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::npfs::testkit::*;
    use crate::fs::npfs::*;
    use crate::status::{STATUS_BUFFER_OVERFLOW, STATUS_SUCCESS};

    // --- io -----------------------------------------------------------------------------------

    #[test]
    fn a_write_then_a_read() {
        let mut pipe = pipe(0);
        assert_eq!(put(&mut pipe, End::Client, b"hello"), WriteStep::Done(5));
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(5), b"hello".to_vec())
        );
    }

    #[test]
    fn a_read_shorter_than_the_data() {
        let mut pipe = pipe(0);
        assert_eq!(
            put(&mut pipe, End::Client, b"0123456789"),
            WriteStep::Done(10)
        );
        assert_eq!(
            get(&mut pipe, End::Server, 4),
            (ReadOutcome::Moved(4), b"0123".to_vec())
        );
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(6), b"456789".to_vec())
        );
    }

    #[test]
    fn three_writes_one_read() {
        let mut pipe = pipe(0);
        for piece in [b"ab", b"cd", b"ef"] {
            assert_eq!(put(&mut pipe, End::Client, piece), WriteStep::Done(2));
        }
        assert_eq!(total(&pipe), 6);
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(6), b"abcdef".to_vec())
        );
    }

    #[test]
    fn zero_byte_writes_and_reads() {
        let mut pipe = pipe(0);
        // A zero-byte write completes and queues nothing.
        assert_eq!(put(&mut pipe, End::Client, b""), WriteStep::Done(0));
        assert_eq!(total(&pipe), 0);
        // A zero-byte read on the empty pipe waits; a write wakes it, and it moves nothing.
        assert_eq!(
            pipe.read(End::Server, &mut [], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        let answer = pipe.write(End::Client, 1, WRITER);
        let WriteStep::Feed { ticket, .. } = answer.outcome else {
            panic!("{:?}", answer.outcome)
        };
        let answer = pipe.feed(ticket, b"x");
        assert_eq!(answer.outcome, WriteStep::Done(1));
        assert_eq!(woken(answer.wake), [READER]);
        assert_eq!(
            pipe.read(End::Server, &mut [], Some(READER)).outcome,
            ReadOutcome::Moved(0)
        );
        assert_eq!(total(&pipe), 1);
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(1), b"x".to_vec())
        );
        // A zero-byte read with 2 bytes queued: at once, nothing taken.
        assert_eq!(put(&mut pipe, End::Client, b"yz"), WriteStep::Done(2));
        assert_eq!(
            pipe.read(End::Server, &mut [], Some(READER)).outcome,
            ReadOutcome::Moved(0)
        );
        assert_eq!(total(&pipe), 2);
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(2), b"yz".to_vec())
        );
    }

    #[test]
    fn peeks_as_captured() {
        let mut pipe = pipe(0);
        assert_eq!(
            put(&mut pipe, End::Client, b"peekdata12"),
            WriteStep::Done(10)
        );
        // No buffer: the total alone, and the buffer overflows.
        let (peeked, bytes) = peek(&pipe, End::Server, 0).unwrap();
        assert_eq!((peeked.header.read_data_available, bytes.len()), (10, 0));
        assert_eq!(peeked.status(0), STATUS_BUFFER_OVERFLOW);
        // A 4-byte buffer: its 4 bytes.
        let (peeked, bytes) = peek(&pipe, End::Server, 4).unwrap();
        assert_eq!((peeked.copied, bytes.as_slice()), (4, &b"peek"[..]));
        assert_eq!(peeked.status(4), STATUS_BUFFER_OVERFLOW);
        // A 64-byte buffer: all 10, byte mode's message counts 0.
        let (peeked, bytes) = peek(&pipe, End::Server, 64).unwrap();
        assert_eq!(bytes, b"peekdata12");
        assert_eq!(peeked.status(64), STATUS_SUCCESS);
        assert_eq!(
            peeked.header,
            FilePipePeekBuffer {
                named_pipe_state: 3,
                read_data_available: 10,
                number_of_messages: 0,
                message_length: 0,
            }
        );
        // Two writes, peeked as one.
        assert_eq!(put(&mut pipe, End::Client, b"+more"), WriteStep::Done(5));
        let (peeked, bytes) = peek(&pipe, End::Server, 64).unwrap();
        assert_eq!(peeked.header.read_data_available, 15);
        assert_eq!(bytes, b"peekdata12+more");
        // Nothing was consumed.
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(15), b"peekdata12+more".to_vec())
        );
        // The empty pipe: nothing, a success.
        let (peeked, bytes) = peek(&pipe, End::Server, 64).unwrap();
        assert_eq!((peeked.header.read_data_available, bytes.len()), (0, 0));
        assert_eq!(peeked.status(64), STATUS_SUCCESS);
        assert_eq!(peeked.status(0), STATUS_SUCCESS);
    }

    // --- peek ---------------------------------------------------------------------------------

    #[test]
    fn the_peek_buffer() {
        const RUN: [u8; 13] = [
            1, 2, b'F', b'2', b'K', 0, b'p', b'e', b'e', b'k', 0xFE, 0xFF, 0x7F,
        ];
        let mut pipe = pipe(0);
        assert_eq!(put(&mut pipe, End::Client, &RUN), WriteStep::Done(13));
        // A 64-byte output buffer: the header, then the 13 bytes; Information 16 + 13.
        let room = peek_data_room(64).unwrap();
        let mut data = vec![0xCC; room as usize];
        let peeked = pipe.peek(End::Server, 0, &mut data).unwrap();
        assert_eq!(peeked.status(room), STATUS_SUCCESS);
        assert_eq!(PEEK_HEADER + peeked.copied, 16 + 13);
        assert_eq!(
            rtl::pod::Pod::as_bytes(&peeked.header),
            [3, 0, 0, 0, 13, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(data[..13], RUN);
        assert!(data[13..].iter().all(|&b| b == 0xCC));
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(13), RUN.to_vec())
        );
        // The empty pipe: Information 16, available 0.
        let peeked = pipe.peek(End::Server, 0, &mut data).unwrap();
        assert_eq!((peeked.copied, peeked.header.read_data_available), (0, 0));
        // An 8-byte buffer is refused; one as long as the header overflows, available 13.
        assert_eq!(peek_data_room(8), Err(PipeError::InvalidParameter));
        assert_eq!(PipeError::InvalidParameter.status().0, 0xC000_000D);
        assert_eq!(put(&mut pipe, End::Client, &RUN), WriteStep::Done(13));
        let room = peek_data_room(16).unwrap();
        let peeked = pipe.peek(End::Server, 0, &mut []).unwrap();
        assert_eq!(peeked.status(room).0, 0x8000_0005);
        assert_eq!((peeked.copied, peeked.header.read_data_available), (0, 13));
    }

    #[test]
    fn a_peek_in_chunks() {
        let mut pipe = pipe(0);
        for piece in [&b"0123"[..], b"456", b"789ab"] {
            assert!(matches!(
                put(&mut pipe, End::Client, piece),
                WriteStep::Done(_)
            ));
        }
        let mut data = [0; 5];
        assert_eq!(pipe.peek(End::Server, 0, &mut data).unwrap().copied, 5);
        assert_eq!(&data, b"01234");
        assert_eq!(pipe.peek(End::Server, 5, &mut data).unwrap().copied, 5);
        assert_eq!(&data, b"56789");
        assert_eq!(pipe.peek(End::Server, 10, &mut data).unwrap().copied, 2);
        assert_eq!(&data[..2], b"ab");
        assert_eq!(pipe.peek(End::Server, 12, &mut data).unwrap().copied, 0);
        // Part of the head entry read: the peek starts after it.
        assert_eq!(get(&mut pipe, End::Server, 2).1, b"01");
        assert_eq!(pipe.peek(End::Server, 1, &mut data).unwrap().copied, 5);
        assert_eq!(&data, b"34567");
    }

    // --- ends ---------------------------------------------------------------------------------

    #[test]
    fn the_write_end_closed_with_data_left() {
        let mut pipe = pipe(0);
        assert_eq!(put(&mut pipe, End::Client, b"tail"), WriteStep::Done(4));
        assert!(pipe.cleanup(End::Client).is_empty());
        // The data is still peeked, the pipe closing, and read.
        let (peeked, bytes) = peek(&pipe, End::Server, 64).unwrap();
        assert_eq!(bytes, b"tail");
        assert_eq!(peeked.header.named_pipe_state, PipeState::Closing as u32);
        assert_eq!(peeked.header.named_pipe_state, 4);
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(4), b"tail".to_vec())
        );
        // Drained: reads and peeks fail broken (109), again and again.
        for _ in 0..2 {
            assert_eq!(
                get(&mut pipe, End::Server, 64).0,
                ReadOutcome::Failed(PipeError::Broken)
            );
        }
        assert_eq!(
            pipe.read(End::Server, &mut [], Some(READER)).outcome,
            ReadOutcome::Failed(PipeError::Broken)
        );
        assert_eq!(peek(&pipe, End::Server, 64).err(), Some(PipeError::Broken));
        assert_eq!(PipeError::Broken.status().0, 0xC000_014B);
        assert!(!pipe.is_unused());
        assert!(pipe.cleanup(End::Server).is_empty());
        assert!(pipe.is_unused());
    }

    #[test]
    fn the_write_end_closed_nothing_left() {
        let mut pipe = pipe(0);
        assert!(pipe.cleanup(End::Client).is_empty());
        assert_eq!(
            get(&mut pipe, End::Server, 64).0,
            ReadOutcome::Failed(PipeError::Broken)
        );
    }

    #[test]
    fn a_waiting_read_ended_by_the_write_end_closing() {
        let mut pipe = pipe(0);
        assert_eq!(
            pipe.read(End::Server, &mut [0; 64], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        assert_eq!(woken(pipe.cleanup(End::Client)), [READER]);
        assert_eq!(
            get(&mut pipe, End::Server, 64).0,
            ReadOutcome::Failed(PipeError::Broken)
        );
    }

    #[test]
    fn the_read_end_closed() {
        let mut pipe = pipe(0);
        assert_eq!(put(&mut pipe, End::Client, b"left"), WriteStep::Done(4));
        assert!(pipe.cleanup(End::Server).is_empty());
        // Writes fail closing (232), even of zero bytes.
        assert_eq!(
            put(&mut pipe, End::Client, b"x"),
            WriteStep::Failed(PipeError::Closing)
        );
        assert_eq!(
            put(&mut pipe, End::Client, b""),
            WriteStep::Failed(PipeError::Closing)
        );
        assert_eq!(PipeError::Closing.status().0, 0xC000_00B1);
        // A flush has nothing left to wait for.
        assert_eq!(pipe.flush(End::Client, FLUSHER).outcome, FlushOutcome::Done);
        // The unread bytes went with the reader.
        assert_eq!(pipe.queue(Direction::Inbound).available(), 0);
        assert_eq!(pipe.state(End::Client), PipeState::Closing);
        assert!(!pipe.is_unused());
        assert!(pipe.cleanup(End::Client).is_empty());
        assert!(pipe.is_unused());
    }

    #[test]
    fn a_closed_end_answers_nothing_more() {
        let mut pipe = pipe(0);
        assert!(pipe.cleanup(End::Server).is_empty());
        assert!(pipe.cleanup(End::Server).is_empty());
        assert_eq!(
            get(&mut pipe, End::Server, 64).0,
            ReadOutcome::Failed(PipeError::Broken)
        );
        assert_eq!(
            pipe.peek(End::Server, 0, &mut []).err(),
            Some(PipeError::Broken)
        );
        assert_eq!(
            pipe.read(End::Server, &mut [0; 4], None).outcome,
            ReadOutcome::Moved(0)
        );
        assert_eq!(
            pipe.flush(End::Server, FLUSHER).outcome,
            FlushOutcome::Failed(PipeError::Broken)
        );
    }

    // --- flush, connection, one call per end --------------------------------------------------

    #[test]
    fn a_flush_waits_until_the_reader_drains_the_queue() {
        let mut pipe = pipe(0);
        assert_eq!(pipe.flush(End::Client, FLUSHER).outcome, FlushOutcome::Done);
        assert_eq!(put(&mut pipe, End::Client, b"abc"), WriteStep::Done(3));
        assert_eq!(pipe.flush(End::Client, FLUSHER).outcome, FlushOutcome::Wait);
        let answer = pipe.read(End::Server, &mut [0; 2], Some(READER));
        assert!(answer.wake.is_empty());
        let answer = pipe.read(End::Server, &mut [0; 2], Some(READER));
        assert_eq!(woken(answer.wake), [FLUSHER]);
        assert_eq!(pipe.flush(End::Client, FLUSHER).outcome, FlushOutcome::Done);
        // Cancelled, then woken by the reader's close.
        assert_eq!(put(&mut pipe, End::Client, b"abc"), WriteStep::Done(3));
        assert_eq!(pipe.flush(End::Client, FLUSHER).outcome, FlushOutcome::Wait);
        pipe.cancel_flush(End::Client, FLUSHER);
        assert_eq!(get(&mut pipe, End::Server, 1).0, ReadOutcome::Moved(1));
        assert_eq!(pipe.flush(End::Client, FLUSHER).outcome, FlushOutcome::Wait);
        assert_eq!(woken(pipe.cleanup(End::Server)), [FLUSHER]);
        assert_eq!(pipe.flush(End::Client, FLUSHER).outcome, FlushOutcome::Done);
    }

    #[test]
    fn a_listening_pipe() {
        let size = ring_size(0).unwrap();
        let queue = || Queue::new(vec![0; size], 0).ok().unwrap();
        let mut pipe = Pipe::new(queue(), queue());
        assert_eq!(pipe.state(End::Server), PipeState::Listening);
        assert_eq!(
            get(&mut pipe, End::Server, 4).0,
            ReadOutcome::Failed(PipeError::Listening)
        );
        assert_eq!(
            pipe.write(End::Server, 4, WRITER).outcome,
            WriteStep::Failed(PipeError::Listening)
        );
        assert_eq!(
            pipe.peek(End::Server, 0, &mut []).err(),
            Some(PipeError::InvalidState)
        );
        assert_eq!(pipe.connect(), Ok(()));
        assert_eq!(pipe.connect(), Err(PipeError::NotAvailable));
        assert_eq!(pipe.state(End::Server), PipeState::Connected);
        // A server gone before any client: the instance is unused.
        let mut pipe = Pipe::new(queue(), queue());
        assert!(pipe.cleanup(End::Server).is_empty());
        assert!(pipe.is_unused());
        assert_eq!(pipe.connect(), Err(PipeError::NotAvailable));
    }

    #[test]
    fn one_waiting_call_per_end() {
        let mut pipe = pipe(0);
        assert_eq!(
            pipe.read(End::Server, &mut [0; 4], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        assert_eq!(
            pipe.read(End::Server, &mut [0; 4], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        assert_eq!(
            pipe.read(End::Server, &mut [0; 4], Some(Waiter(9))).outcome,
            ReadOutcome::Failed(PipeError::Busy)
        );
        let writer = Writer::start(&mut pipe, End::Client, &[0; 5000]);
        assert!(writer.waits());
        assert_eq!(
            pipe.write(End::Client, 1, Waiter(9)).outcome,
            WriteStep::Failed(PipeError::Busy)
        );
    }

    #[test]
    fn both_directions() {
        let mut pipe = pipe(64);
        // The server writes the outbound queue and the client reads it, apart from the inbound one.
        assert_eq!(
            put(&mut pipe, End::Server, b"to the client"),
            WriteStep::Done(13)
        );
        assert_eq!(
            put(&mut pipe, End::Client, b"to the server"),
            WriteStep::Done(13)
        );
        assert_eq!(pipe.queue(Direction::Outbound).available(), 13);
        assert_eq!(pipe.queue(Direction::Inbound).available(), 13);
        assert_eq!(get(&mut pipe, End::Client, 64).1, b"to the client");
        assert_eq!(get(&mut pipe, End::Server, 64).1, b"to the server");
        // A pending write outbound, read through by the client; a read waiting inbound meanwhile.
        let data: Vec<u8> = (0..100).collect();
        let mut out = Writer::start(&mut pipe, End::Server, &data);
        assert!(out.waits());
        assert_eq!(
            pipe.read(End::Server, &mut [0; 8], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        let mut got: Vec<u8> = Vec::new();
        while got.len() < data.len() {
            let mut buf = [0; 30];
            if let ReadOutcome::Moved(moved) =
                pipe.read(End::Client, &mut buf, Some(Waiter(7))).outcome
            {
                got.extend(&buf[..moved as usize]);
            }
            if out.waits() {
                out.resume(&mut pipe);
            }
        }
        assert_eq!(got, data);
        assert_eq!(out.step, WriteStep::Done(100));
        // The client's close breaks the server's waiting read, and closes the server's writes.
        assert_eq!(woken(pipe.cleanup(End::Client)), [READER]);
        assert_eq!(
            get(&mut pipe, End::Server, 8).0,
            ReadOutcome::Failed(PipeError::Broken)
        );
        assert_eq!(
            put(&mut pipe, End::Server, b"x"),
            WriteStep::Failed(PipeError::Closing)
        );
    }
}
