//! The tests' pipe, and the service's read and write loops they drive it with.

use super::*;

pub(super) const READER: Waiter = Waiter(1);
pub(super) const WRITER: Waiter = Waiter(2);
pub(super) const FLUSHER: Waiter = Waiter(3);
/// The service's copy chunk.
pub(super) const CHUNK: usize = 512;

/// A pipe as CreatePipe makes it, of `quota` both ways, its client connected.
pub(super) fn pipe(quota: u32) -> Pipe<Vec<u8>> {
    let queue = |quota| {
        let size = ring_size(quota).unwrap();
        Queue::new(vec![0; size], quota).unwrap()
    };
    let mut pipe = Pipe::new(queue(quota), queue(quota));
    pipe.connect().unwrap();
    pipe
}

/// A write in progress as the service drives it: the caller's bytes, fed a chunk at a time.
pub(super) struct Writer {
    pub(super) data: Vec<u8>,
    pub(super) step: WriteStep,
    /// The waiters its first feeding woke.
    pub(super) woke: Vec<Waiter>,
}

impl Writer {
    /// Begin writing `data` through `end`, and feed it as far as it goes.
    pub(super) fn start(pipe: &mut Pipe<Vec<u8>>, end: End, data: &[u8]) -> Writer {
        let answer = pipe.write(end, data.len() as u32, WRITER);
        assert!(answer.wake.is_empty());
        let mut writer = Writer {
            data: data.to_vec(),
            step: answer.outcome,
            woke: Vec::new(),
        };
        writer.woke = writer.run(pipe);
        writer
    }

    /// Feed while the write asks for bytes: the waiters the feeding woke.
    pub(super) fn run(&mut self, pipe: &mut Pipe<Vec<u8>>) -> Vec<Waiter> {
        let mut woken = Vec::new();
        while let WriteStep::Feed {
            ticket,
            offset,
            room,
        } = self.step
        {
            let from = offset as usize;
            let count = (room as usize).min(CHUNK).min(self.data.len() - from);
            let answer = pipe.feed(ticket, &self.data[from..from + count]);
            woken.extend(answer.wake.iter());
            self.step = answer.outcome;
        }
        woken
    }

    /// Woken: ask where the write stands, and feed on.
    pub(super) fn resume(&mut self, pipe: &mut Pipe<Vec<u8>>) -> Vec<Waiter> {
        let WriteStep::Wait(ticket) = self.step else {
            panic!("resuming a write that does not wait: {:?}", self.step);
        };
        let answer = pipe.feed(ticket, &[]);
        let mut woken: Vec<Waiter> = answer.wake.iter().collect();
        self.step = answer.outcome;
        woken.extend(self.run(pipe));
        woken
    }

    pub(super) fn ticket(&self) -> WriteTicket {
        match self.step {
            WriteStep::Wait(ticket) | WriteStep::Feed { ticket, .. } => ticket,
            step => panic!("no ticket: {step:?}"),
        }
    }

    pub(super) fn waits(&self) -> bool {
        matches!(self.step, WriteStep::Wait(_))
    }
}

/// A whole write's outcome, for one that should not wait.
pub(super) fn put(pipe: &mut Pipe<Vec<u8>>, end: End, data: &[u8]) -> WriteStep {
    Writer::start(pipe, end, data).step
}

/// A read through `end` as the service makes it: the first chunk names the reader, the next
/// ones take what more is there. The outcome, and the bytes.
pub(super) fn get(pipe: &mut Pipe<Vec<u8>>, end: End, len: usize) -> (ReadOutcome, Vec<u8>) {
    let (outcome, bytes, _) = get_waking(pipe, end, len);
    (outcome, bytes)
}

/// [`get`], and the waiters the read woke.
pub(super) fn get_waking(
    pipe: &mut Pipe<Vec<u8>>,
    end: End,
    len: usize,
) -> (ReadOutcome, Vec<u8>, Vec<Waiter>) {
    let mut buf = vec![0; len];
    let first = len.min(CHUNK);
    let answer = pipe.read(end, &mut buf[..first], Some(READER));
    let mut woke: Vec<Waiter> = answer.wake.iter().collect();
    let ReadOutcome::Moved(mut moved) = answer.outcome else {
        return (answer.outcome, Vec::new(), woke);
    };
    // On while each chunk comes back full.
    let mut full = moved as usize == first;
    while full && (moved as usize) < len {
        let from = moved as usize;
        let to = (from + CHUNK).min(len);
        let answer = pipe.read(end, &mut buf[from..to], None);
        woke.extend(answer.wake.iter());
        let ReadOutcome::Moved(more) = answer.outcome else {
            panic!("a continuation failed or waited");
        };
        moved += more;
        full = more as usize == to - from;
    }
    buf.truncate(moved as usize);
    (ReadOutcome::Moved(moved), buf, woke)
}

/// PeekNamedPipe's total through the server end.
pub(super) fn total(pipe: &Pipe<Vec<u8>>) -> u32 {
    pipe.peek(End::Server, 0, &mut [])
        .unwrap()
        .header
        .read_data_available
}

/// A peek through `end` into a buffer of `room` data bytes: the answer and the bytes copied.
pub(super) fn peek(
    pipe: &Pipe<Vec<u8>>,
    end: End,
    room: usize,
) -> Result<(Peeked, Vec<u8>), PipeError> {
    let mut buf = vec![0xCC; room];
    let peeked = pipe.peek(end, 0, &mut buf)?;
    buf.truncate(peeked.copied as usize);
    Ok((peeked, buf))
}

pub(super) fn woken(wake: Wake) -> Vec<Waiter> {
    wake.iter().collect()
}

/// The capture's 10000-byte run.
pub(super) fn big() -> Vec<u8> {
    (0..10000u32).map(|i| (i * 7 + i / 251) as u8).collect()
}
