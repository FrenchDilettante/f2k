//! What a port's service routine and its DPC share: the byte ring the routine fills and the DPC
//! empties, and the DPC's drain interlock (i8042prt's DpcInterlockKeyboard).

use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU8, Ordering::SeqCst};

/// The ring the service routine fills and the DPC empties: the bytes in arrival order. One
/// producer (the service routine, which runs under its interrupt object's lock) and one consumer
/// (the DPC's drain, which [`DrainInterlock`] keeps to one processor at a time); the routine may
/// run between any two of the DPC's instructions, on the DPC's processor or another, so the indexes
/// are atomics and each side writes only its own. A byte is stored before the index that hands it
/// over, and read before the index that gives its slot back, both sequentially consistent: it holds
/// on any number of processors.
pub struct ByteRing {
    bytes: [AtomicU8; Self::CAPACITY],
    /// Bytes taken (the DPC's) and bytes put (the service routine's), both counting up.
    taken: AtomicU32,
    put: AtomicU32,
    lost: AtomicU32,
}

impl ByteRing {
    pub const CAPACITY: usize = 64;

    pub const fn new() -> Self {
        ByteRing {
            bytes: [const { AtomicU8::new(0) }; Self::CAPACITY],
            taken: AtomicU32::new(0),
            put: AtomicU32::new(0),
            lost: AtomicU32::new(0),
        }
    }

    /// The service routine's side: keep `byte`; false (and counted) when the ring is full.
    pub fn push(&self, byte: u8) -> bool {
        let put = self.put.load(SeqCst);
        if put.wrapping_sub(self.taken.load(SeqCst)) as usize == Self::CAPACITY {
            self.lost.fetch_add(1, SeqCst);
            return false;
        }
        self.bytes[put as usize % Self::CAPACITY].store(byte, SeqCst);
        self.put.store(put.wrapping_add(1), SeqCst);
        true
    }

    /// The DPC's side: the oldest byte, if any.
    pub fn pop(&self) -> Option<u8> {
        let taken = self.taken.load(SeqCst);
        if taken == self.put.load(SeqCst) {
            return None;
        }
        let byte = self.bytes[taken as usize % Self::CAPACITY].load(SeqCst);
        self.taken.store(taken.wrapping_add(1), SeqCst);
        Some(byte)
    }

    /// Bytes lost to a full ring so far.
    pub fn lost(&self) -> u32 {
        self.lost.load(SeqCst)
    }
}

/// The DPC's interlock, i8042prt's DpcInterlockKeyboard: a DPC is dequeued before its routine
/// runs, so the service routine on another processor may queue it again there while it runs, and
/// two runs at once would take the ring's bytes out of order. The first run to enter drains; a run
/// entering meanwhile leaves at once and makes the first drain once more, so no byte waits for a
/// next interrupt. -1 while no run drains.
pub struct DrainInterlock(AtomicI32);

impl DrainInterlock {
    pub const fn new() -> Self {
        DrainInterlock(AtomicI32::new(-1))
    }

    /// Run `drain` once for every DPC run that entered while it ran (itself included), or not at
    /// all when another run is draining (that run drains for this one).
    pub fn run(&self, mut drain: impl FnMut()) {
        if self.0.fetch_add(1, SeqCst) != -1 {
            return;
        }
        loop {
            drain();
            if self.0.fetch_sub(1, SeqCst) == 0 {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    /// The ring keeps its bytes in order; a byte that finds it full is lost and counted.
    #[test]
    fn the_ring_keeps_order_and_counts_losses() {
        let ring = ByteRing::new();
        assert_eq!(ring.pop(), None);
        for byte in 0..ByteRing::CAPACITY as u8 {
            assert!(ring.push(byte));
        }
        assert!(!ring.push(0xEE));
        assert_eq!(ring.lost(), 1);
        assert_eq!(ring.pop(), Some(0));
        assert!(ring.push(0xEF));
        let rest: Vec<u8> = core::iter::from_fn(|| ring.pop()).collect();
        assert_eq!(rest.len(), ByteRing::CAPACITY);
        assert_eq!((rest[0], rest[ByteRing::CAPACITY - 1]), (1, 0xEF));
    }

    /// The drain interlock: a run alone drains once; runs entering while one drains add a drain
    /// each to it and drain nothing themselves; once it is over, the next run drains again.
    #[test]
    fn the_drain_interlock_runs_one_drain_at_a_time() {
        let interlock = DrainInterlock::new();
        let mut drains = 0;
        interlock.run(|| drains += 1);
        assert_eq!(drains, 1);
        let mut outer = 0;
        interlock.run(|| {
            outer += 1;
            if outer == 1 {
                let mut inner = 0;
                interlock.run(|| inner += 1);
                interlock.run(|| inner += 1);
                assert_eq!(inner, 0, "a run entering mid-drain drains nothing");
            }
        });
        assert_eq!(outer, 3, "the first run drains for the two that entered");
        interlock.run(|| drains += 1);
        assert_eq!(drains, 2);
    }

    /// The drain interlock across threads standing in for processors: the drains never overlap,
    /// and every entry is covered by a drain that starts after it.
    #[test]
    fn the_drain_interlock_never_overlaps_across_processors() {
        use std::sync::atomic::AtomicBool;
        let interlock = DrainInterlock::new();
        let busy = AtomicBool::new(false);
        let drained = AtomicU32::new(0);
        let entries: u32 = if cfg!(miri) { 20 } else { 2_000 };
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..entries {
                        interlock.run(|| {
                            assert!(!busy.swap(true, SeqCst), "two drains at once");
                            drained.fetch_add(1, SeqCst);
                            busy.store(false, SeqCst);
                        });
                    }
                });
            }
        });
        assert_eq!(drained.load(SeqCst), 4 * entries);
        assert_eq!(interlock.0.load(SeqCst), -1);
    }
}
