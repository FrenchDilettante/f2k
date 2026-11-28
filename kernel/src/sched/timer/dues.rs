//! The bucket heads' due times as the clock interrupt reads them: Windows 2000's one unlocked read
//! of dispatcher state, made explicit.
//!
//! The clock interrupt checks the timer table's hand pair at every full tick, without the
//! dispatcher lock (an interrupt above the dispatch level may not take it), as Windows 2000's
//! KeUpdateSystemTime reads its timer table's list heads unlocked. So the table publishes each
//! bucket's earliest due time here, whenever the bucket's head changes, and the clock reads only
//! this.
//!
//! A due is 64 bits and this target's atomics stop at 32, so each bucket's due is two words and a
//! sequence count, a sequence lock: the writer makes the count odd, writes the two words, and makes
//! it even again (release); a reader takes the words between two reads of an even, unchanged count
//! (acquire), and reads again otherwise. Writers are serialized by the dispatcher lock (they write
//! only inside the dispatcher's calls). A reader on another processor waits out a write for a few
//! instructions; the clock on the writer's own processor never meets one, since the writer masks
//! interrupts across it (a reader there would read again forever).

use core::sync::atomic::{fence, AtomicU32, Ordering};

use super::TIMER_TABLE_SIZE;
use crate::level::{At, Clock};

/// An empty bucket's published due: never reached by the clock's interrupt time.
pub(super) const NO_DUE: u64 = u64::MAX;

/// Every bucket's published due: two words and a sequence count each.
pub(super) struct PublishedDues {
    /// Odd while a write is under way; advanced by two per write.
    sequence: [AtomicU32; TIMER_TABLE_SIZE],
    low: [AtomicU32; TIMER_TABLE_SIZE],
    high: [AtomicU32; TIMER_TABLE_SIZE],
}

impl PublishedDues {
    /// Every bucket empty.
    const fn new() -> Self {
        PublishedDues {
            sequence: [const { AtomicU32::new(0) }; TIMER_TABLE_SIZE],
            low: [const { AtomicU32::new(NO_DUE as u32) }; TIMER_TABLE_SIZE],
            high: [const { AtomicU32::new((NO_DUE >> 32) as u32) }; TIMER_TABLE_SIZE],
        }
    }

    /// Publish `bucket`'s earliest due time, none for an empty bucket. Called inside the
    /// dispatcher's calls, which its lock serializes; masked, so the clock on this processor never
    /// finds the write half done.
    pub(super) fn set(&self, bucket: usize, due: Option<u64>) {
        let due = due.unwrap_or(NO_DUE);
        let _masked = crate::pcr::pcr().mask_guard();
        let sequence = self.sequence[bucket].load(Ordering::Relaxed);
        self.sequence[bucket].store(sequence.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        self.low[bucket].store(due as u32, Ordering::Relaxed);
        self.high[bucket].store((due >> 32) as u32, Ordering::Relaxed);
        self.sequence[bucket].store(sequence.wrapping_add(2), Ordering::Release);
    }

    /// `bucket`'s published due, whole: the two words read between two equal, even sequence
    /// counts.
    pub(super) fn get(&self, bucket: usize) -> u64 {
        loop {
            let before = self.sequence[bucket].load(Ordering::Acquire);
            if before & 1 == 0 {
                let low = self.low[bucket].load(Ordering::Relaxed) as u64;
                let high = self.high[bucket].load(Ordering::Relaxed) as u64;
                fence(Ordering::Acquire);
                if self.sequence[bucket].load(Ordering::Relaxed) == before {
                    return high << 32 | low;
                }
            }
            core::hint::spin_loop();
        }
    }

    /// Whether `bucket`'s earliest due time is due by `now`: the clock's read, at its level.
    fn due(&self, _clock: &At<Clock>, bucket: usize, now: u64) -> bool {
        let due = self.get(bucket);
        due != NO_DUE && due <= now
    }
}

/// The published bucket dues of the kernel's one timer table.
#[cfg(target_arch = "x86")]
pub(super) fn published() -> &'static PublishedDues {
    static DUES: PublishedDues = PublishedDues::new();
    &DUES
}

/// The published bucket dues on the host: every test thread has a dispatcher, and a table, of its
/// own.
#[cfg(not(target_arch = "x86"))]
pub(super) fn published() -> &'static PublishedDues {
    extern crate std;
    std::thread_local! {
        static DUES: &'static PublishedDues =
            std::boxed::Box::leak(std::boxed::Box::new(PublishedDues::new()));
    }
    DUES.with(|dues| *dues)
}

/// The clock's expiry check at the transition to tick `tick_low`, from its interrupt: the bucket of
/// tick N-1 first, then the bucket of tick N, against `now` (the already-advanced interrupt time),
/// through the dues the table published — no dispatcher lock, which the interrupt may not take.
/// The result is the firing bucket's tick, the argument the deferred expiry work carries.
pub fn hand_due(clock: &At<Clock>, now: u64, tick_low: u32) -> Option<u32> {
    let dues = published();
    let previous = tick_low.wrapping_sub(1);
    if dues.due(clock, (previous as usize) & (TIMER_TABLE_SIZE - 1), now) {
        return Some(previous);
    }
    if dues.due(clock, (tick_low as usize) & (TIMER_TABLE_SIZE - 1), now) {
        return Some(tick_low);
    }
    None
}

/// Whether `bucket`'s published due is `due` (the audit's check of the clock's view).
pub(super) fn published_matches(bucket: usize, due: u64) -> bool {
    published().get(bucket) == due
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader on another processor never sees half of a write: every due it reads is one a
    /// writer published whole (each write here keeps its two words equal), however the two
    /// interleave.
    #[test]
    fn a_reader_elsewhere_never_sees_half_a_due() {
        const WRITES: u32 = if cfg!(miri) { 40 } else { 20_000 };
        let dues: &'static PublishedDues =
            std::boxed::Box::leak(std::boxed::Box::new(PublishedDues::new()));
        let writer = std::thread::spawn(move || {
            for n in 1..=WRITES {
                dues.set(0, Some(u64::from(n) << 32 | u64::from(n)));
            }
        });
        let mut last = 0;
        while last != WRITES {
            let due = dues.get(0);
            if due == NO_DUE {
                continue;
            }
            let (high, low) = ((due >> 32) as u32, due as u32);
            assert_eq!(high, low, "a due read whole");
            assert!(low >= last, "dues read in their writer's order");
            last = low;
        }
        writer.join().expect("the writer panicked");
    }
}
