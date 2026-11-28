//! A queue's ring: its entries, their headers and bytes, and what a read or peek takes from them.

use super::{resolve_quota, ring_size, Direction, Waiter, WriteStep, ENTRY_OVERHEAD, HEADER};

/// The write in progress on a queue: always its last entry, its header in the ring from the start.
#[derive(Clone, Copy, Debug)]
pub(super) struct Write {
    pub(super) serial: u32,
    pub(super) waiter: Waiter,
    /// The write's length; its header holds it.
    pub(super) len: u32,
    /// The bytes fed into the ring so far.
    pub(super) fed: u32,
    /// The bytes of it read so far.
    pub(super) read: u32,
    /// Whether its charge fitted the quota when it began: it never waits, and a close of the
    /// reading end completes it (Windows had buffered it and completed it at once).
    pub(super) fits: bool,
    /// Whether its writer waits to be woken.
    pub(super) waiting: bool,
}

/// A write another call finished (completed or failed) while its writer waited, kept until the
/// writer comes back for it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Finished {
    pub(super) serial: u32,
    pub(super) step: WriteStep,
}

/// One direction's data queue: its entries in the lent ring, its quota, its write in progress and
/// its waiters.
pub struct Queue<S> {
    ring: S,
    /// Which queue of its pipe this is, for the tickets of its writes.
    pub(super) direction: Direction,
    pub(super) quota: u32,
    /// The ring offset of the next byte to consume: an entry's header, or the head entry's data
    /// once its header is taken.
    pub(super) start: usize,
    /// The ring bytes in use from `start`: headers and unread data.
    pub(super) used: usize,
    /// The data bytes left of the head entry, once its header is taken off the ring (0: none
    /// taken).
    pub(super) head_left: u32,
    /// The entries queued, each charged [`ENTRY_OVERHEAD`]: the completed ones and the write in
    /// progress.
    pub(super) entries: u32,
    /// The data bytes in the ring, unread.
    pub(super) buffered: u32,
    pub(super) write: Option<Write>,
    pub(super) finished: Option<Finished>,
    /// The read waiting for data.
    pub(super) reader: Option<Waiter>,
    /// The flush waiting for the queue to drain.
    pub(super) drain: Option<Waiter>,
    pub(super) serial: u32,
}

impl<S: AsRef<[u8]> + AsMut<[u8]>> Queue<S> {
    /// An empty queue of `quota` (0 for the default) over `ring`; the ring back when it is shorter
    /// than [`ring_size`] asks. A direction the pipe lacks (an anonymous pipe's outbound queue) can
    /// take the smallest ring, of quota 1: no call reaches it.
    pub fn new(ring: S, quota: u32) -> Result<Queue<S>, S> {
        match ring_size(quota) {
            Some(needed) if ring.as_ref().len() >= needed => Ok(Queue {
                ring,
                direction: Direction::Inbound,
                quota: resolve_quota(quota),
                start: 0,
                used: 0,
                head_left: 0,
                entries: 0,
                buffered: 0,
                write: None,
                finished: None,
                reader: None,
                drain: None,
                serial: 0,
            }),
            _ => Err(ring),
        }
    }

    /// The queue's quota (FilePipeLocalInformation's, which no service answers yet).
    #[cfg_attr(target_arch = "x86", allow(dead_code))]
    pub fn quota(&self) -> u32 {
        self.quota
    }

    /// The bytes a read could take: every queued byte, a pending write's included, whether or not
    /// they are in the ring yet (PeekNamedPipe's total, the peek's ReadDataAvailable).
    pub fn available(&self) -> u32 {
        self.buffered.saturating_add(self.unfed())
    }

    /// The quota left: the quota less every entry's charge (FilePipeLocalInformation's
    /// WriteQuotaAvailable), 0 while a pending write overdraws it.
    #[cfg_attr(target_arch = "x86", allow(dead_code))]
    pub fn quota_available(&self) -> u32 {
        u32::try_from(u64::from(self.quota).saturating_sub(self.charged())).unwrap_or(0)
    }

    pub(super) fn capacity(&self) -> usize {
        self.ring.as_ref().len()
    }

    pub(super) fn room(&self) -> usize {
        self.capacity() - self.used
    }

    /// The bytes of the write in progress still with its writer.
    fn unfed(&self) -> u32 {
        self.write.map_or(0, |write| write.len - write.fed)
    }

    /// What everything queued is charged: each entry's overhead and its unread bytes, a pending
    /// write's unfed ones included.
    pub(super) fn charged(&self) -> u64 {
        u64::from(ENTRY_OVERHEAD) * u64::from(self.entries)
            + u64::from(self.buffered)
            + u64::from(self.unfed())
    }

    pub(super) fn within_quota(&self) -> bool {
        self.charged() <= u64::from(self.quota)
    }

    /// Whether the head entry is the write in progress (the last entry, so the only one).
    pub(super) fn head_is_write(&self) -> bool {
        self.write.is_some() && self.entries == 1
    }

    /// Copy the ring's bytes from `at` into `dst`, across its wrap.
    fn copy_out(&self, at: usize, dst: &mut [u8]) {
        let ring = self.ring.as_ref();
        let first = dst.len().min(ring.len() - at);
        let (head, tail) = dst.split_at_mut(first);
        head.copy_from_slice(&ring[at..at + first]);
        tail.copy_from_slice(&ring[..tail.len()]);
    }

    /// Append `bytes` after the ring's last, across its wrap.
    pub(super) fn push(&mut self, bytes: &[u8]) {
        debug_assert!(bytes.len() <= self.room(), "a pipe's ring overrun");
        let capacity = self.capacity();
        let at = (self.start + self.used) % capacity;
        let first = bytes.len().min(capacity - at);
        let ring = self.ring.as_mut();
        ring[at..at + first].copy_from_slice(&bytes[..first]);
        ring[..bytes.len() - first].copy_from_slice(&bytes[first..]);
        self.used += bytes.len();
    }

    /// Take the ring's first bytes into `dst`.
    fn pop(&mut self, dst: &mut [u8]) {
        self.copy_out(self.start, dst);
        self.start = (self.start + dst.len()) % self.capacity();
        self.used -= dst.len();
    }

    /// The entry length in the header at `at`.
    fn header_at(&self, at: usize) -> u32 {
        let mut header = [0; HEADER];
        self.copy_out(at, &mut header);
        u32::from_le_bytes(header)
    }

    /// Visit each run of unread data in the ring, in order, as (ring offset, length), while
    /// `visit` answers true.
    fn runs(&self, mut visit: impl FnMut(usize, usize) -> bool) {
        let capacity = self.capacity();
        let mut at = self.start;
        let mut left = self.entries;
        if self.head_left > 0 {
            let present = match self.write {
                Some(write) if self.head_is_write() => write.fed - write.read,
                _ => self.head_left,
            };
            if !visit(at, present as usize) {
                return;
            }
            at = (at + present as usize) % capacity;
            left -= 1;
        }
        while left > 0 {
            let len = self.header_at(at);
            at = (at + HEADER) % capacity;
            // The last entry, the write in progress, holds what it has been fed; nothing of it is
            // read while its header is still in the ring.
            let present = match self.write {
                Some(write) if left == 1 => write.fed,
                _ => len,
            };
            if present == 0 || !visit(at, present as usize) {
                return;
            }
            at = (at + present as usize) % capacity;
            left -= 1;
        }
    }

    /// Copy the unread data from `skip` bytes in into `dst`, consuming nothing: the count copied.
    pub(super) fn peek(&self, skip: u32, dst: &mut [u8]) -> u32 {
        let capacity = self.capacity();
        let mut skip = skip as usize;
        let mut copied = 0;
        self.runs(|at, len| {
            if skip >= len {
                skip -= len;
                return true;
            }
            let count = (len - skip).min(dst.len() - copied);
            self.copy_out((at + skip) % capacity, &mut dst[copied..copied + count]);
            skip = 0;
            copied += count;
            copied < dst.len()
        });
        copied as u32
    }

    /// Move unread data from the front into `dst`, across entries (byte mode reads past a write's
    /// end): the count moved. An entry read to its end leaves the queue, and its charge with it.
    pub(super) fn take(&mut self, dst: &mut [u8]) -> u32 {
        let mut moved = 0;
        while moved < dst.len() && self.buffered > 0 {
            if self.head_left == 0 {
                let mut header = [0; HEADER];
                self.pop(&mut header);
                self.head_left = u32::from_le_bytes(header);
            }
            let head_is_write = self.head_is_write();
            let present = match self.write {
                Some(write) if head_is_write => write.fed - write.read,
                _ => self.head_left,
            };
            let count = (present as usize).min(dst.len() - moved);
            if count == 0 {
                break;
            }
            self.pop(&mut dst[moved..moved + count]);
            moved += count;
            self.buffered -= count as u32;
            self.head_left -= count as u32;
            if let Some(write) = self.write.as_mut().filter(|_| head_is_write) {
                write.read += count as u32;
            }
            if self.head_left == 0 {
                self.entries -= 1;
            }
        }
        moved as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::npfs::testkit::*;
    use crate::fs::npfs::*;

    #[test]
    fn the_storage_a_quota_needs() {
        assert_eq!(ring_size(0), Some(4096 + HEADER));
        assert_eq!(ring_size(1), Some(1 + HEADER));
        assert_eq!(
            Queue::new(vec![0; 4099], 4096).err().map(|ring| ring.len()),
            Some(4099)
        );
        assert_eq!(
            Queue::new(vec![0; 4100], 0).ok().map(|queue| queue.quota()),
            Some(DEFAULT_QUOTA)
        );
    }

    // --- the ring -----------------------------------------------------------------------------

    #[test]
    fn entries_across_the_ring_wrap() {
        // A 64-byte quota, a 68-byte ring: the start walks round, so headers and data straddle the
        // wrap at every offset.
        let mut pipe = pipe(64);
        for round in 0..200u32 {
            let len = 1 + (round % 37) as usize;
            let data: Vec<u8> = (0..len).map(|i| (round as usize * 31 + i) as u8).collect();
            assert_eq!(
                put(&mut pipe, End::Client, &data),
                WriteStep::Done(len as u32)
            );
            let mut peeked = vec![0; len];
            assert_eq!(
                pipe.peek(End::Server, 0, &mut peeked).unwrap().copied as usize,
                len
            );
            assert_eq!(peeked, data);
            assert_eq!(get(&mut pipe, End::Server, len).1, data);
        }
        // Two entries at once (24 + 9 and 24 + 7 at most fill the quota), round the wrap.
        for round in 0..100u32 {
            let a: Vec<u8> = (0..(round % 9 + 1)).map(|i| i as u8).collect();
            let b: Vec<u8> = (0..(round % 7 + 1)).map(|i| 0x80 | i as u8).collect();
            assert!(matches!(
                put(&mut pipe, End::Client, &a),
                WriteStep::Done(_)
            ));
            assert!(matches!(
                put(&mut pipe, End::Client, &b),
                WriteStep::Done(_)
            ));
            assert_eq!(get(&mut pipe, End::Server, 64).1, [a, b].concat());
        }
    }

    #[test]
    fn a_header_split_by_the_wrap() {
        // A 68-byte ring: two entries of 4 + 30 and 4 + 28 read leave the start 2 bytes before its
        // end.
        let mut pipe = pipe(64);
        assert_eq!(put(&mut pipe, End::Client, &[1; 30]), WriteStep::Done(30));
        assert_eq!(get(&mut pipe, End::Server, 30).0, ReadOutcome::Moved(30));
        assert_eq!(put(&mut pipe, End::Client, &[2; 28]), WriteStep::Done(28));
        assert_eq!(get(&mut pipe, End::Server, 28).0, ReadOutcome::Moved(28));
        assert_eq!(pipe.queue(Direction::Inbound).start, 66);
        assert_eq!(put(&mut pipe, End::Client, b"split"), WriteStep::Done(5));
        let mut data = [0; 5];
        assert_eq!(pipe.peek(End::Server, 0, &mut data).unwrap().copied, 5);
        assert_eq!(&data, b"split");
        assert_eq!(get(&mut pipe, End::Server, 64).1, b"split");
    }

    #[test]
    fn a_pending_write_across_the_wrap() {
        // A pending write fed round the ring's end as reads free its start.
        let mut pipe = pipe(64);
        assert_eq!(put(&mut pipe, End::Client, &[0; 40]), WriteStep::Done(40));
        assert_eq!(get(&mut pipe, End::Server, 40).0, ReadOutcome::Moved(40));
        let data: Vec<u8> = (0..200).collect();
        let mut writer = Writer::start(&mut pipe, End::Client, &data);
        let mut got = Vec::new();
        while got.len() < data.len() {
            let (outcome, bytes) = get(&mut pipe, End::Server, 23);
            if let ReadOutcome::Moved(_) = outcome {
                got.extend(bytes);
            }
            if writer.waits() {
                writer.resume(&mut pipe);
            }
        }
        assert_eq!(got, data);
        assert_eq!(writer.step, WriteStep::Done(200));
    }
}
