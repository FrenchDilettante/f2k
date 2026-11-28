//! A queue's write in progress: beginning, feeding, settling against the quota, cancelling, and
//! what each end's close does to it.

use super::ring::{Finished, Queue, Write};
use super::{PipeError, Waiter, Wake, WriteStep, WriteTicket, ENTRY_OVERHEAD, HEADER};

impl<S: AsRef<[u8]> + AsMut<[u8]>> Queue<S> {
    /// After a read freed room or charge: complete the write in progress once all of it is in the
    /// ring and the charges fit the quota, or wake its writer to feed more once there is room; and
    /// wake a flush once the queue is drained.
    pub(super) fn settle(&mut self, wake: &mut Wake) {
        if let Some(write) = self.write {
            if write.fed == write.len && self.within_quota() {
                self.finish(WriteStep::Done(write.len));
                if write.waiting {
                    wake.add(write.waiter);
                }
            } else if write.waiting && write.fed < write.len && self.room() > 0 {
                self.write.as_mut().expect("a write in progress").waiting = false;
                wake.add(write.waiter);
            }
        }
        if self.available() == 0 {
            if let Some(flusher) = self.drain.take() {
                wake.add(flusher);
            }
        }
    }

    /// End the write in progress for its writer to collect: its entry, if it completed, stays as
    /// any other.
    fn finish(&mut self, step: WriteStep) {
        let write = self.write.take().expect("a write in progress");
        self.finished = Some(Finished {
            serial: write.serial,
            step,
        });
    }

    /// Take the write in progress's entry off the queue, the bytes of it unread with it (only the
    /// last entry can go, and the write's is always the last).
    fn remove_write(&mut self) {
        let header_taken = self.head_is_write() && self.head_left > 0;
        let write = self.write.take().expect("a write in progress");
        if header_taken {
            // Its header is taken and part of it read: what is left of it is all the ring holds.
            let present = write.fed - write.read;
            debug_assert_eq!(self.used, present as usize);
            self.used = 0;
            self.buffered -= present;
            self.head_left = 0;
        } else {
            self.used -= HEADER + write.fed as usize;
            self.buffered -= write.fed;
        }
        self.entries -= 1;
    }

    /// Where the write in progress stands, registering its writer when it must wait.
    fn step(&mut self) -> WriteStep {
        let room = self.room();
        let within_quota = self.within_quota();
        let write = self.write.as_mut().expect("a write in progress");
        let ticket = WriteTicket {
            direction: self.direction,
            serial: write.serial,
        };
        if write.fed == write.len && within_quota {
            let len = write.len;
            self.write = None;
            return WriteStep::Done(len);
        }
        let room = room.min((write.len - write.fed) as usize);
        if room == 0 {
            write.waiting = true;
            WriteStep::Wait(ticket)
        } else {
            write.waiting = false;
            WriteStep::Feed {
                ticket,
                offset: write.fed,
                room: room as u32,
            }
        }
    }

    /// Begin a write of `len` bytes (not 0): its entry queued, its header in the ring.
    pub(super) fn begin(&mut self, len: u32, waiter: Waiter) -> WriteStep {
        if self.write.is_some() {
            return WriteStep::Failed(PipeError::Busy);
        }
        // A finished write its writer never came back for (a writer ended in between) is
        // forgotten.
        self.finished = None;
        let charge = u64::from(ENTRY_OVERHEAD) + u64::from(len);
        let fits = self.charged() + charge <= u64::from(self.quota);
        // With no write in progress every entry's charge fits the quota, and an entry takes no more
        // ring than its charge: a ring of the quota and one header always has a header's room.
        self.push(&len.to_le_bytes());
        self.entries += 1;
        self.serial = self.serial.wrapping_add(1);
        self.write = Some(Write {
            serial: self.serial,
            waiter,
            len,
            fed: 0,
            read: 0,
            fits,
            waiting: false,
        });
        self.step()
    }

    /// Feed the write in progress `serial` with `bytes` (as many as fit), then where it stands.
    pub(super) fn feed(&mut self, serial: u32, bytes: &[u8], wake: &mut Wake) -> WriteStep {
        match (self.write, self.finished) {
            (Some(write), _) if write.serial == serial => {
                let count = bytes
                    .len()
                    .min(self.room())
                    .min((write.len - write.fed) as usize);
                if count > 0 {
                    self.push(&bytes[..count]);
                    self.buffered += count as u32;
                    self.write.as_mut().expect("a write in progress").fed += count as u32;
                    if let Some(reader) = self.reader.take() {
                        wake.add(reader);
                    }
                }
                self.step()
            }
            (_, Some(finished)) if finished.serial == serial => {
                self.finished = None;
                finished.step
            }
            // A write the queue no longer knows: cancelled.
            _ => WriteStep::Failed(PipeError::Broken),
        }
    }

    /// Cancel the write `serial`: in progress, its entry and its unread bytes go; completed by
    /// another's call, its bytes stay.
    pub(super) fn cancel_write(&mut self, serial: u32, wake: &mut Wake) {
        match (self.write, self.finished) {
            (Some(write), _) if write.serial == serial => {
                self.remove_write();
                if self.available() == 0 {
                    if let Some(flusher) = self.drain.take() {
                        wake.add(flusher);
                    }
                }
            }
            (_, Some(finished)) if finished.serial == serial => self.finished = None,
            _ => {}
        }
    }

    /// The reading end closed: what is queued can never be read, so it goes. A write that fitted
    /// completes (Windows had buffered it), a pending one fails STATUS_PIPE_BROKEN, as the
    /// capture's pending write does when the read end closes; a flush waiting on the queue is
    /// woken to find the reader gone.
    pub(super) fn reader_closed(&mut self, wake: &mut Wake) {
        if let Some(write) = self.write {
            let step = if write.fits {
                WriteStep::Done(write.len)
            } else {
                WriteStep::Failed(PipeError::Broken)
            };
            self.finish(step);
            if write.waiting {
                wake.add(write.waiter);
            }
        }
        self.start = 0;
        self.used = 0;
        self.head_left = 0;
        self.entries = 0;
        self.buffered = 0;
        if let Some(reader) = self.reader.take() {
            wake.add(reader);
        }
        if let Some(flusher) = self.drain.take() {
            wake.add(flusher);
        }
    }

    /// The writing end closed: what it wrote stays to be read. Its waiting reader is woken (to the
    /// data, or STATUS_PIPE_BROKEN). A pending write of its own goes, failing STATUS_PIPE_BROKEN; a
    /// write that fitted, still being fed, is left to complete.
    pub(super) fn writer_closed(&mut self, wake: &mut Wake) {
        if let Some(write) = self.write.filter(|write| !write.fits) {
            self.remove_write();
            self.finished = Some(Finished {
                serial: write.serial,
                step: WriteStep::Failed(PipeError::Broken),
            });
            if write.waiting {
                wake.add(write.waiter);
            }
        }
        if let Some(reader) = self.reader.take() {
            wake.add(reader);
        }
        if let Some(flusher) = self.drain.take() {
            wake.add(flusher);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::fs::npfs::testkit::*;
    use crate::fs::npfs::*;

    // --- create: the quotas -------------------------------------------------------------------

    /// 1-byte writes until one waits: how many completed, and PeekNamedPipe's total then.
    fn one_byte_writes(quota: u32) -> (u32, u32) {
        let mut pipe = pipe(quota);
        let mut done = 0;
        loop {
            let writer = Writer::start(&mut pipe, End::Client, b"q");
            if writer.waits() {
                return (done, total(&pipe));
            }
            assert_eq!(writer.step, WriteStep::Done(1));
            done += 1;
        }
    }

    #[test]
    fn quotas_as_captured() {
        // CreatePipe(nSize 0): 163, then 164; 1: 0, then 1; 4096 as 0; 65536: 2621, then 2622.
        assert_eq!(one_byte_writes(0), (163, 164));
        assert_eq!(one_byte_writes(1), (0, 1));
        assert_eq!(one_byte_writes(4096), (163, 164));
        assert_eq!(one_byte_writes(65536), (2621, 2622));
    }

    #[test]
    fn a_waiting_one_byte_write_completes_once_read() {
        // The quota-1 pipe: the byte waits, counted; reading it completes the write.
        let mut pipe = pipe(1);
        let mut writer = Writer::start(&mut pipe, End::Client, b"q");
        assert!(writer.waits());
        assert_eq!(total(&pipe), 1);
        let answer = pipe.read(End::Server, &mut [0; 64], Some(READER));
        assert_eq!(answer.outcome, ReadOutcome::Moved(1));
        assert_eq!(woken(answer.wake), [WRITER]);
        writer.resume(&mut pipe);
        assert_eq!(writer.step, WriteStep::Done(1));
        assert_eq!(total(&pipe), 0);
    }

    #[test]
    fn the_quota_exactly_full() {
        // One write charged the whole quota completes; then a 1-byte write waits, and a zero-byte
        // one completes.
        let mut pipe = pipe(4096);
        assert_eq!(
            put(&mut pipe, End::Client, &[b'a'; 4072]),
            WriteStep::Done(4072)
        );
        assert_eq!(pipe.queue(Direction::Inbound).quota_available(), 0);
        assert_eq!(put(&mut pipe, End::Client, b""), WriteStep::Done(0));
        assert!(Writer::start(&mut pipe, End::Client, b"b").waits());
        // A byte more than the quota waits.
        let mut pipe = self::pipe(4096);
        assert!(Writer::start(&mut pipe, End::Client, &[b'a'; 4073]).waits());
        // Two entries filling it exactly: 24 + 2000 and 24 + 2048.
        let mut pipe = self::pipe(4096);
        assert_eq!(
            put(&mut pipe, End::Client, &[b'a'; 2000]),
            WriteStep::Done(2000)
        );
        assert_eq!(
            put(&mut pipe, End::Client, &[b'b'; 2048]),
            WriteStep::Done(2048)
        );
        assert_eq!(total(&pipe), 4048);
        let (outcome, bytes) = get(&mut pipe, End::Server, 8192);
        assert_eq!(outcome, ReadOutcome::Moved(4048));
        assert!(bytes[..2000].iter().all(|&b| b == b'a'));
        assert!(bytes[2000..].iter().all(|&b| b == b'b'));
    }

    #[test]
    fn a_partly_read_entry_is_charged_what_is_left() {
        let mut pipe = pipe(4096);
        assert_eq!(
            put(&mut pipe, End::Client, &[b'a'; 4072]),
            WriteStep::Done(4072)
        );
        assert_eq!(get(&mut pipe, End::Server, 2).0, ReadOutcome::Moved(2));
        // 24 + 4070 charged: 2 bytes are free, not a new entry's 26.
        let writer = Writer::start(&mut pipe, End::Client, b"bc");
        assert!(writer.waits());
        pipe.cancel_write(writer.ticket());
        assert_eq!(get(&mut pipe, End::Server, 24).0, ReadOutcome::Moved(24));
        assert_eq!(put(&mut pipe, End::Client, b"bc"), WriteStep::Done(2));
        assert_eq!(pipe.queue(Direction::Inbound).quota_available(), 0);
    }

    // --- block --------------------------------------------------------------------------------

    #[test]
    fn a_waiting_read_woken_by_a_write() {
        let mut pipe = pipe(0);
        assert_eq!(
            pipe.read(End::Server, &mut [0; 64], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        let answer = pipe.write(End::Client, 4, WRITER);
        let WriteStep::Feed {
            ticket,
            offset: 0,
            room: 4,
        } = answer.outcome
        else {
            panic!("{:?}", answer.outcome)
        };
        let answer = pipe.feed(ticket, b"wake");
        assert_eq!(answer.outcome, WriteStep::Done(4));
        assert_eq!(woken(answer.wake), [READER]);
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(4), b"wake".to_vec())
        );
    }

    #[test]
    fn a_large_write_into_a_small_pipe() {
        let big = big();
        let mut pipe = pipe(4096);
        let mut writer = Writer::start(&mut pipe, End::Client, &big);
        // It waits, every byte counted.
        assert!(writer.waits());
        assert_eq!(total(&pipe), 10000);
        // A 1000-byte read gets 1000 of them, and the writer is woken to feed more...
        let mut buf = vec![0; 1000];
        let answer = pipe.read(End::Server, &mut buf, Some(READER));
        assert_eq!(answer.outcome, ReadOutcome::Moved(1000));
        assert_eq!(woken(answer.wake), [WRITER]);
        assert_eq!(buf, big[..1000]);
        assert!(writer.resume(&mut pipe).is_empty());
        // ...and still waits: 24 + 9000 is past the quota.
        assert!(writer.waits());
        assert_eq!(total(&pipe), 9000);
        // Reading on as the capture's reader does (the total, then that much) gets the rest in
        // order, and the write completes.
        let mut got = buf;
        while got.len() < big.len() {
            let want = total(&pipe) as usize;
            assert!(want > 0);
            let (outcome, bytes) = get(&mut pipe, End::Server, want);
            match outcome {
                ReadOutcome::Moved(_) => got.extend(bytes),
                ReadOutcome::Wait => pipe.cancel_read(End::Server, READER),
                ReadOutcome::Failed(error) => panic!("{error:?}"),
            }
            if writer.waits() {
                writer.resume(&mut pipe);
            }
        }
        assert_eq!(got, big);
        assert_eq!(writer.step, WriteStep::Done(10000));
        assert_eq!(total(&pipe), 0);
    }

    #[test]
    fn a_pending_write_completes_once_its_rest_fits() {
        let big = big();
        let mut pipe = pipe(4096);
        let mut writer = Writer::start(&mut pipe, End::Client, &big);
        // Read until 4073 are left: 24 + 4073 is one byte past the quota.
        let mut read = 0;
        while read < 10000 - 4073 {
            let want = (10000 - 4073 - read).min(4096);
            let (outcome, _) = get(&mut pipe, End::Server, want);
            let ReadOutcome::Moved(moved) = outcome else {
                panic!("{outcome:?}")
            };
            read += moved as usize;
            writer.resume(&mut pipe);
            assert!(writer.waits(), "completed with {} left", 10000 - read);
        }
        assert_eq!(read, 10000 - 4073);
        // One byte more read: it fits, and the read wakes the writer for its last bytes.
        let answer = pipe.read(End::Server, &mut [0; 1], Some(READER));
        assert_eq!(answer.outcome, ReadOutcome::Moved(1));
        assert_eq!(woken(answer.wake), [WRITER]);
        writer.resume(&mut pipe);
        assert_eq!(writer.step, WriteStep::Done(10000));
        assert_eq!(total(&pipe), 4072);
        assert_eq!(get(&mut pipe, End::Server, 8192).1, big[10000 - 4072..]);
    }

    #[test]
    fn a_waiting_reader_terminated() {
        let mut pipe = pipe(0);
        assert_eq!(
            pipe.read(End::Server, &mut [0; 64], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        pipe.cancel_read(End::Server, READER);
        assert_eq!(total(&pipe), 0);
        // The pipe still usable; a write wakes nobody.
        let answer = pipe.write(End::Client, 5, WRITER);
        let WriteStep::Feed { ticket, .. } = answer.outcome else {
            panic!("{:?}", answer.outcome)
        };
        let answer = pipe.feed(ticket, b"after");
        assert_eq!(answer.outcome, WriteStep::Done(5));
        assert!(answer.wake.is_empty());
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(5), b"after".to_vec())
        );
    }

    #[test]
    fn a_woken_reader_cancelled_changes_nothing() {
        let mut pipe = pipe(0);
        assert_eq!(
            pipe.read(End::Server, &mut [0; 64], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        assert_eq!(put(&mut pipe, End::Client, b"data"), WriteStep::Done(4));
        pipe.cancel_read(End::Server, READER);
        assert_eq!(get(&mut pipe, End::Server, 64).1, b"data");
    }

    #[test]
    fn a_waiting_writer_terminated() {
        // The capture: the total after it 0, a read then gets nothing, and the pipe goes on.
        let mut pipe = pipe(4096);
        let writer = Writer::start(&mut pipe, End::Client, &big());
        assert!(writer.waits());
        assert!(pipe.cancel_write(writer.ticket()).is_empty());
        assert_eq!(total(&pipe), 0);
        assert_eq!(
            pipe.read(End::Server, &mut [0; 64], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        pipe.cancel_read(End::Server, READER);
        assert_eq!(put(&mut pipe, End::Client, b"after"), WriteStep::Done(5));
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(5), b"after".to_vec())
        );
        // A cancel once it is forgotten does nothing; its ticket answers broken.
        assert!(pipe.cancel_write(writer.ticket()).is_empty());
        assert_eq!(
            pipe.feed(writer.ticket(), &[]).outcome,
            WriteStep::Failed(PipeError::Broken)
        );
    }

    #[test]
    fn a_waiting_writer_terminated_after_part_was_read() {
        let big = big();
        let mut pipe = pipe(4096);
        assert_eq!(put(&mut pipe, End::Client, b"before"), WriteStep::Done(6));
        let mut writer = Writer::start(&mut pipe, End::Client, &big);
        assert!(writer.waits());
        // The earlier write and part of the pending one read.
        assert_eq!(
            get(&mut pipe, End::Server, 1006).1,
            [&b"before"[..], &big[..1000]].concat()
        );
        writer.resume(&mut pipe);
        assert!(writer.waits());
        // Cancelled: the rest of it goes; what was read stays read.
        pipe.cancel_write(writer.ticket());
        assert_eq!(total(&pipe), 0);
        assert_eq!(pipe.queue(Direction::Inbound).quota_available(), 4096);
        assert_eq!(put(&mut pipe, End::Client, b"after"), WriteStep::Done(5));
        assert_eq!(get(&mut pipe, End::Server, 64).1, b"after");
    }

    #[test]
    fn a_waiting_writer_terminated_behind_other_entries() {
        let mut pipe = pipe(4096);
        assert_eq!(
            put(&mut pipe, End::Client, &[b'a'; 3000]),
            WriteStep::Done(3000)
        );
        let writer = Writer::start(&mut pipe, End::Client, &[b'b'; 3000]);
        assert!(writer.waits());
        assert_eq!(total(&pipe), 6000);
        pipe.cancel_write(writer.ticket());
        assert_eq!(total(&pipe), 3000);
        let (outcome, bytes) = get(&mut pipe, End::Server, 8192);
        assert_eq!(outcome, ReadOutcome::Moved(3000));
        assert!(bytes.iter().all(|&b| b == b'a'));
    }

    #[test]
    fn a_write_completed_by_a_read_keeps_its_bytes_when_cancelled() {
        let mut pipe = pipe(4096);
        assert_eq!(
            put(&mut pipe, End::Client, &[b'a'; 4072]),
            WriteStep::Done(4072)
        );
        let writer = Writer::start(&mut pipe, End::Client, b"bc");
        assert!(writer.waits());
        // The read completes it, and wakes its writer...
        let answer = pipe.read(End::Server, &mut [0; 100], Some(READER));
        assert_eq!(woken(answer.wake), [WRITER]);
        // ...which ends before it comes back: the bytes stay.
        pipe.cancel_write(writer.ticket());
        assert_eq!(total(&pipe), 3974);
        assert_eq!(get(&mut pipe, End::Server, 8192).1[3972..], *b"bc");
    }

    #[test]
    fn a_write_completed_by_a_read_is_collected_by_its_writer() {
        let mut pipe = pipe(4096);
        assert_eq!(
            put(&mut pipe, End::Client, &[b'a'; 4072]),
            WriteStep::Done(4072)
        );
        let mut writer = Writer::start(&mut pipe, End::Client, b"bc");
        let answer = pipe.read(End::Server, &mut [0; 100], Some(READER));
        assert_eq!(woken(answer.wake), [WRITER]);
        writer.resume(&mut pipe);
        assert_eq!(writer.step, WriteStep::Done(2));
        // Collected once: the next write begins afresh.
        assert_eq!(put(&mut pipe, End::Client, b"d"), WriteStep::Done(1));
    }

    #[test]
    fn a_waiting_write_ended_by_the_read_end_closing() {
        let mut pipe = pipe(4096);
        let mut writer = Writer::start(&mut pipe, End::Client, &big());
        assert!(writer.waits());
        assert_eq!(woken(pipe.cleanup(End::Server)), [WRITER]);
        writer.resume(&mut pipe);
        assert_eq!(writer.step, WriteStep::Failed(PipeError::Broken));
    }

    #[test]
    fn a_fitting_write_completes_when_the_read_end_closes_while_it_is_fed() {
        let mut pipe = pipe(4096);
        let answer = pipe.write(End::Client, 2000, WRITER);
        let WriteStep::Feed { ticket, .. } = answer.outcome else {
            panic!("{:?}", answer.outcome)
        };
        assert_eq!(
            pipe.feed(ticket, &[0; 512]).outcome,
            WriteStep::Feed {
                ticket,
                offset: 512,
                room: 1488
            }
        );
        assert!(pipe.cleanup(End::Server).is_empty());
        assert_eq!(pipe.feed(ticket, &[0; 512]).outcome, WriteStep::Done(2000));
    }

    #[test]
    fn the_write_end_closed_under_its_own_waiting_write() {
        let mut pipe = pipe(4096);
        assert_eq!(put(&mut pipe, End::Client, b"kept"), WriteStep::Done(4));
        let mut writer = Writer::start(&mut pipe, End::Client, &big());
        assert!(writer.waits());
        assert_eq!(woken(pipe.cleanup(End::Client)), [WRITER]);
        writer.resume(&mut pipe);
        assert_eq!(writer.step, WriteStep::Failed(PipeError::Broken));
        assert_eq!(
            get(&mut pipe, End::Server, 64),
            (ReadOutcome::Moved(4), b"kept".to_vec())
        );
        assert_eq!(
            get(&mut pipe, End::Server, 64).0,
            ReadOutcome::Failed(PipeError::Broken)
        );
    }

    #[test]
    fn a_read_waits_for_bytes_a_writer_has_yet_to_feed() {
        let mut pipe = pipe(0);
        let answer = pipe.write(End::Client, 3, WRITER);
        let WriteStep::Feed { ticket, .. } = answer.outcome else {
            panic!("{:?}", answer.outcome)
        };
        // Counted, not yet in the ring: a zero-byte read completes, a read waits.
        assert_eq!(total(&pipe), 3);
        assert_eq!(
            pipe.read(End::Server, &mut [], Some(READER)).outcome,
            ReadOutcome::Moved(0)
        );
        assert_eq!(
            pipe.read(End::Server, &mut [0; 8], Some(READER)).outcome,
            ReadOutcome::Wait
        );
        let answer = pipe.feed(ticket, b"abc");
        assert_eq!(woken(answer.wake), [READER]);
        assert_eq!(get(&mut pipe, End::Server, 8).1, b"abc");
    }

    /// A small deterministic generator.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, below: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 33) % below
        }
    }

    #[test]
    fn writes_and_reads_against_a_model() {
        // Random writes (fitting and pending), reads of random lengths and cancelled writers, each
        // waiter calling again only once woken: the bytes arrive in order, the totals agree, the
        // ring never overruns, with no write in progress the quota holds, and a reader and a writer
        // never both wait unwoken.
        for quota in [1, 7, 64, 300, 4096] {
            let mut rng = Lcg(u64::from(quota));
            let mut pipe = pipe(quota);
            let mut sent: Vec<u8> = Vec::new();
            let mut received: Vec<u8> = Vec::new();
            let mut writer: Option<Writer> = None;
            let mut writer_woken = false;
            let mut reader_waits = false;
            let mut next = 0u8;
            for round in 0..4000 {
                let draining = round >= 3000;
                let mut woke = Vec::new();
                match rng.next(3) {
                    0 if writer.is_none() && !draining => {
                        let len = rng.next(2 * u64::from(quota) + 50) as usize;
                        let data: Vec<u8> = (0..len)
                            .map(|_| {
                                next = next.wrapping_add(1);
                                next
                            })
                            .collect();
                        sent.extend(&data);
                        let started = Writer::start(&mut pipe, End::Client, &data);
                        woke.extend(&started.woke);
                        if !matches!(started.step, WriteStep::Done(_)) {
                            assert!(started.waits());
                            writer = Some(started);
                            writer_woken = false;
                        }
                    }
                    1 if writer.as_ref().is_some_and(Writer::waits)
                        && !draining
                        && rng.next(8) == 0 =>
                    {
                        // The writer ends: its unread bytes go.
                        let ticket = writer.take().map(|writer| writer.ticket()).unwrap();
                        woke.extend(pipe.cancel_write(ticket).iter());
                        sent.truncate(received.len() + total(&pipe) as usize);
                    }
                    _ if !reader_waits => {
                        let len = rng.next(2 * u64::from(quota) + 20) as usize;
                        let (outcome, bytes, read_woke) = get_waking(&mut pipe, End::Server, len);
                        woke.extend(read_woke);
                        match outcome {
                            ReadOutcome::Moved(_) => received.extend(bytes),
                            ReadOutcome::Wait => reader_waits = true,
                            ReadOutcome::Failed(error) => panic!("{error:?}"),
                        }
                    }
                    _ => {}
                }
                // Wake whom the calls named, and let a woken writer go on.
                loop {
                    for waiter in woke.drain(..) {
                        match waiter {
                            READER => reader_waits = false,
                            WRITER => writer_woken = true,
                            other => panic!("woke {other:?}"),
                        }
                    }
                    let Some(active) = writer.as_mut().filter(|_| writer_woken) else {
                        break;
                    };
                    writer_woken = false;
                    woke = active.resume(&mut pipe);
                    if let WriteStep::Done(len) = active.step {
                        assert_eq!(len as usize, active.data.len());
                        writer = None;
                    }
                }
                assert!(
                    !(reader_waits && writer.is_some()),
                    "a reader and a writer both waiting"
                );
                let queue = pipe.queue(Direction::Inbound);
                assert_eq!(received.len() + queue.available() as usize, sent.len());
                assert!(queue.used <= queue.capacity());
                assert_eq!(sent[..received.len()], received);
                if queue.write.is_none() {
                    assert!(queue.within_quota());
                }
            }
            // Drained in the end: every byte sent arrived.
            assert!(writer.is_none());
            assert_eq!(received, sent);
        }
    }
}
