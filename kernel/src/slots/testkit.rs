//! The pools' tests' shared record, codec and pool type, on [`HostPages`](super::HostPages).

use std::boxed::Box;

use super::{Codec, Id, Inline, KernelId, Match, Record, Reuse, Slots};

/// A test record: the index it was written fresh for, and a value its owner sets.
#[derive(Debug)]
pub(super) struct Rec {
    pub(super) index: u32,
    pub(super) value: u32,
}

// SAFETY: `write_fresh` writes a whole record.
unsafe impl Record for Rec {
    unsafe fn write_fresh(at: *mut Self, index: u32) {
        // SAFETY: the caller's contract.
        unsafe { at.write(Rec { index, value: 0 }) };
    }
}

/// Kernel-style ids with a small limit and either reuse order.
pub(super) struct Small<const MAX: u32, const LIFO: bool>;

impl<const MAX: u32, const LIFO: bool> Codec for Small<MAX, LIFO> {
    type Id = Id<()>;

    const LANES: usize = 1;
    const MAX_INDEX: u32 = MAX;
    const MAX_UNIQ: u16 = 0xFFFE;
    const RESERVED_LOW: u32 = 0;
    const REUSE: Reuse = if LIFO { Reuse::Lifo } else { Reuse::Fifo };

    fn encode(index: u32, uniq: u16) -> Id<()> {
        Id::new(index as u16, uniq)
    }

    fn decode(id: Id<()>) -> Option<(u32, Match)> {
        Some((id.index as u32, Match::Exact(id.uniq)))
    }
}

pub(super) type Kernel<const PER: usize, const N: usize> = Slots<Rec, KernelId<()>, PER, Inline<N>>;

pub(super) fn boxed<P>(pool: P) -> Box<P> {
    Box::new(pool)
}
