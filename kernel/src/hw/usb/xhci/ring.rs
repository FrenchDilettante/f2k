//! The rings: the producer side of the command and transfer rings, and the consumer side of the
//! event ring.
//!
//! A producer ring is a run of TRBs in the common buffer whose last entry is a link TRB pointing
//! back at the base. The producer marches forward monotonically, writing each TRB with the
//! current pass's cycle bit; when it wraps it first rewrites the link TRB with the cycle bit of
//! the pass that just ended (so the controller, still consuming that pass, follows the link and
//! flips its own cycle state) and then flips its own. One usable slot always stays empty, so a
//! full ring is never indistinguishable from an empty one. The controller retires TRBs in order;
//! the driver counts them back ([`Ring::retire`]) to know how full the ring is.
//!
//! The event ring is consumed the other way: the controller writes events with its producer
//! cycle bit, and the driver reads them while the cycle bit matches its own consumer state,
//! flipping that state at each wrap ([`EventRing`]). After consuming, the driver points the
//! controller's dequeue register (ERDP) at the next unread TRB, which also keeps the ring from
//! filling up.

use super::trb::{link, Trb};
use super::{read_u32, write_u32};

/// The byte size of one TRB.
pub const TRB_BYTES: usize = 16;

/// Read the TRB at the byte offset `at` in `mem`.
pub fn read_trb(mem: &[u8], at: usize) -> Trb {
    Trb([
        read_u32(mem, at),
        read_u32(mem, at + 4),
        read_u32(mem, at + 8),
        read_u32(mem, at + 12),
    ])
}

/// Write `trb` at the byte offset `at` in `mem`.
pub fn write_trb(mem: &mut [u8], at: usize, trb: &Trb) {
    for (i, dword) in trb.0.iter().enumerate() {
        write_u32(mem, at + 4 * i, *dword);
    }
}

/// A producer ring: `entries` usable TRBs plus the link TRB at index `entries`, at the bus
/// address `base`.
#[derive(Clone, Copy, Debug)]
pub struct Ring {
    base: u64,
    entries: usize,
    /// TRBs pushed, monotonically.
    prod: usize,
    /// TRBs the controller has retired, monotonically.
    cons: usize,
    /// The cycle bit new TRBs carry.
    cycle: bool,
}

impl Ring {
    /// A fresh ring at `base` with `entries` usable TRBs, its producer at the base with the
    /// first pass's cycle bit set.
    pub const fn new(base: u64, entries: usize) -> Self {
        Ring {
            base,
            entries,
            prod: 0,
            cons: 0,
            cycle: true,
        }
    }

    /// The ring back to empty, its link TRB rewritten for the first pass: the state a
    /// controller reset leaves behind.
    pub fn reset(&mut self, mem: &mut [u8], at: usize) {
        self.prod = 0;
        self.cons = 0;
        self.cycle = true;
        write_trb(mem, at + self.entries * TRB_BYTES, &link(self.base, false));
    }

    /// The ring's base bus address.
    pub fn base(&self) -> u64 {
        self.base
    }

    /// The bus address of the TRB at `index`.
    pub fn trb_bus(&self, index: usize) -> u64 {
        self.base + (index * TRB_BYTES) as u64
    }

    /// How many pushed TRBs the controller has not retired yet.
    pub fn outstanding(&self) -> usize {
        self.prod - self.cons
    }

    /// Whether one more TRB fits: one usable slot always stays empty.
    pub fn can_push(&self) -> bool {
        self.outstanding() + 1 < self.entries
    }

    /// Whether `count` more TRBs all fit — the preflight for a multi-TRB TD, so a refusal
    /// happens before the first TRB is written rather than mid-TD.
    pub fn can_push_many(&self, count: usize) -> bool {
        self.outstanding() + count < self.entries
    }

    /// The cycle bit the next pushed TRB will carry.
    pub fn cycle(&self) -> bool {
        self.cycle
    }

    /// Where the producer will write next: the bus address and cycle bit of the next TRB it
    /// pushes. This is the point a set-dequeue command must move the controller's consumer to
    /// when outstanding TRBs are abandoned, so the controller resumes exactly where the
    /// producer continues.
    pub fn resume_point(&self) -> (u64, bool) {
        if self.prod > 0 && self.prod.is_multiple_of(self.entries) {
            // The next push wraps: it rewrites the link TRB first, then writes index 0 with
            // the flipped cycle bit.
            (self.base, !self.cycle)
        } else {
            (self.trb_bus(self.prod % self.entries), self.cycle)
        }
    }

    /// Push one TRB. False when the ring is full. The TRB's own cycle bit is overridden with
    /// the ring's.
    pub fn push(&mut self, mem: &mut [u8], at: usize, trb: Trb) -> bool {
        if !self.can_push() {
            return false;
        }
        if self.prod > 0 && self.prod.is_multiple_of(self.entries) {
            // The producer wraps: the link TRB terminates the pass that just ended, so it
            // carries that pass's cycle bit; the new pass flips it.
            write_trb(
                mem,
                at + self.entries * TRB_BYTES,
                &link(self.base, self.cycle),
            );
            self.cycle = !self.cycle;
        }
        let index = self.prod % self.entries;
        write_trb(mem, at + index * TRB_BYTES, &trb.with_cycle(self.cycle));
        self.prod += 1;
        true
    }

    /// Count `count` pushed TRBs as retired by the controller.
    pub fn retire(&mut self, count: usize) {
        self.cons += count;
    }
}

/// The event ring's consumer side: `entries` TRBs at the bus address `base`, read while their
/// cycle bit matches the consumer's own state.
#[derive(Clone, Copy, Debug)]
pub struct EventRing {
    base: u64,
    entries: usize,
    /// Events consumed, monotonically.
    cons: usize,
    /// The cycle bit the next event carries.
    cycle: bool,
}

impl EventRing {
    /// A fresh consumer over the ring at `base`, expecting the first pass's cycle bit.
    pub const fn new(base: u64, entries: usize) -> Self {
        EventRing {
            base,
            entries,
            cons: 0,
            cycle: true,
        }
    }

    /// The ring back to empty (a controller reset reprogrammes the registers anyway).
    pub fn reset(&mut self) {
        self.cons = 0;
        self.cycle = true;
    }

    /// The next event, if the controller has written one: its index and the TRB.
    pub fn next(&self, mem: &[u8], at: usize) -> Option<(usize, Trb)> {
        let index = self.cons % self.entries;
        let trb = read_trb(mem, at + index * TRB_BYTES);
        (trb.cycle() == self.cycle).then_some((index, trb))
    }

    /// Consume the event at the consumer's head, advancing past it.
    pub fn advance(&mut self) {
        self.cons += 1;
        if self.cons.is_multiple_of(self.entries) {
            self.cycle = !self.cycle;
        }
    }

    /// The bus address of the next unread TRB: the value ERDP is pointed at after consuming.
    pub fn dequeue_bus(&self) -> u64 {
        self.base + ((self.cons % self.entries) * TRB_BYTES) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::super::trb::{
        enable_slot,
        noop_command,
        CYCLE,
        TOGGLE_CYCLE,
        TYPE_COMMAND_COMPLETION,
        TYPE_ENABLE_SLOT,
        TYPE_LINK,
        TYPE_NOOP_COMMAND,
        TYPE_TRANSFER_EVENT,
    };
    use super::*;

    const BASE: u64 = 0x0050_0000;
    const ENTRIES: usize = 4;

    /// A buffer holding one ring of `ENTRIES` usable TRBs plus the link TRB.
    fn buffer() -> Vec<u8> {
        vec![0u8; (ENTRIES + 1) * TRB_BYTES]
    }

    /// A fresh ring writes its TRBs with the first pass's cycle bit set, in order, and refuses
    /// to fill the last usable slot.
    #[test]
    fn a_fresh_ring_pushes_with_the_first_pass_cycle() {
        let mut mem = buffer();
        let mut ring = Ring::new(BASE, ENTRIES);
        ring.reset(&mut mem, 0);
        // The link TRB sits at index `entries`, pointing back at the base, cycle clear.
        let link_trb = read_trb(&mem, ENTRIES * TRB_BYTES);
        assert_eq!(link_trb.trb_type(), TYPE_LINK);
        assert_eq!(link_trb.parameter(), BASE);
        assert!(!link_trb.cycle());

        for i in 0..ENTRIES - 1 {
            assert!(ring.push(&mut mem, 0, noop_command()), "push {i}");
            let trb = read_trb(&mem, i * TRB_BYTES);
            assert!(trb.cycle(), "pass one carries the cycle bit");
            assert_eq!(trb.trb_type(), TYPE_NOOP_COMMAND);
        }
        assert!(!ring.can_push(), "one usable slot stays empty");
        assert_eq!(ring.outstanding(), ENTRIES - 1);
        assert!(!ring.push(&mut mem, 0, noop_command()), "full");
    }

    /// The producer wraps when its counter reaches a multiple of the entry count: the link TRB
    /// is rewritten with the ended pass's cycle bit, the producer's cycle flips, and the next
    /// TRB lands at index 0 with the new cycle.
    #[test]
    fn wrapping_flips_the_cycle_and_rewrites_the_link() {
        let mut mem = buffer();
        let mut ring = Ring::new(BASE, ENTRIES);
        ring.reset(&mut mem, 0);
        for _ in 0..ENTRIES - 1 {
            ring.push(&mut mem, 0, noop_command());
        }
        ring.retire(ENTRIES - 1);
        // The fourth push fills index 3 without wrapping (the producer is at 3, not a
        // multiple of 4 yet).
        assert_eq!(ring.resume_point(), (BASE + 3 * TRB_BYTES as u64, true));
        assert!(ring.push(&mut mem, 0, noop_command()));
        assert!(read_trb(&mem, 3 * TRB_BYTES).cycle());
        ring.retire(1);

        // The producer is now exactly on a wrap boundary: the resume point names the base
        // with the flipped cycle bit.
        assert_eq!(ring.resume_point(), (BASE, false));
        // The fifth push wraps: the link TRB takes the ended pass's cycle bit...
        assert!(ring.push(&mut mem, 0, enable_slot()));
        let link_trb = read_trb(&mem, ENTRIES * TRB_BYTES);
        assert!(link_trb.cycle(), "the ended pass's cycle bit");
        assert_ne!(link_trb.control() & TOGGLE_CYCLE, 0);
        // ...and index 0 is rewritten with the flipped (clear) cycle bit.
        let first = read_trb(&mem, 0);
        assert!(!first.cycle(), "pass two carries the clear cycle bit");
        assert_eq!(first.trb_type(), TYPE_ENABLE_SLOT);
        assert!(!ring.cycle());
        assert_eq!(ring.resume_point(), (BASE + TRB_BYTES as u64, false));
    }

    /// Landing exactly on a wrap boundary with an empty ring, the resume point promises the
    /// base with the flipped cycle — and the next push delivers exactly that.
    #[test]
    fn the_resume_point_at_a_wrap_boundary_names_the_base() {
        let mut mem = buffer();
        let mut ring = Ring::new(BASE, ENTRIES);
        ring.reset(&mut mem, 0);
        for _ in 0..ENTRIES {
            assert!(ring.push(&mut mem, 0, noop_command()));
            ring.retire(1);
        }
        assert_eq!(ring.outstanding(), 0);
        assert_eq!(ring.resume_point(), (BASE, false));
        assert!(ring.push(&mut mem, 0, noop_command()));
        assert!(!read_trb(&mem, 0).cycle(), "index 0 with the flipped cycle");
        assert!(
            read_trb(&mem, ENTRIES * TRB_BYTES).cycle(),
            "the link TRB with the ended pass's cycle"
        );
    }

    /// A full ring refuses pushes until the controller retires TRBs.
    #[test]
    fn a_full_ring_refuses_until_retired() {
        let mut mem = buffer();
        let mut ring = Ring::new(BASE, ENTRIES);
        ring.reset(&mut mem, 0);
        for _ in 0..ENTRIES - 1 {
            assert!(ring.push(&mut mem, 0, noop_command()));
        }
        assert!(!ring.push(&mut mem, 0, noop_command()), "full");
        ring.retire(2);
        assert!(ring.push(&mut mem, 0, noop_command()));
        assert!(ring.push(&mut mem, 0, noop_command()));
        assert!(!ring.push(&mut mem, 0, noop_command()), "full again");
    }

    /// The event consumer reads events while their cycle bit matches its own, stops at the
    /// first TRB of the other cycle, and flips its state at each wrap; the dequeue bus address
    /// follows the consumer.
    #[test]
    fn the_event_consumer_walks_by_cycle_bit() {
        let mut mem = vec![0u8; 3 * TRB_BYTES];
        let mut events = EventRing::new(BASE, 3);
        assert_eq!(events.next(&mem, 0), None, "all cycle bits clear: empty");

        // The controller writes two events with the first pass's cycle bit set.
        for i in 0..2 {
            let trb = Trb::new(
                0x1000 * (i as u64 + 1),
                0x0100_0000,
                TYPE_COMMAND_COMPLETION | CYCLE,
            );
            write_trb(&mut mem, i * TRB_BYTES, &trb);
        }
        let (index, trb) = events.next(&mem, 0).expect("the first event");
        assert_eq!(index, 0);
        assert_eq!(trb.parameter(), 0x1000);
        assert_eq!(events.dequeue_bus(), BASE);
        events.advance();
        assert_eq!(events.dequeue_bus(), BASE + TRB_BYTES as u64);
        let (_, trb) = events.next(&mem, 0).expect("the second event");
        assert_eq!(trb.parameter(), 0x2000);
        events.advance();
        assert_eq!(events.next(&mem, 0), None, "the third TRB is still empty");
        assert_eq!(events.dequeue_bus(), BASE + 2 * TRB_BYTES as u64);

        // The controller wraps and reuses index 0 with the flipped (clear) cycle bit; the
        // consumer, still on the first pass, does not see it yet.
        let trb = Trb::new(0x3000, 0, TYPE_TRANSFER_EVENT);
        write_trb(&mut mem, 0, &trb);
        assert_eq!(
            events.next(&mem, 0),
            None,
            "the consumer expects the first pass"
        );
        // Consuming the empty third slot wraps the consumer, which then sees the event.
        events.advance();
        let (_, trb) = events.next(&mem, 0).expect("the wrapped event");
        assert_eq!(trb.parameter(), 0x3000);
        assert_eq!(trb.trb_type(), TYPE_TRANSFER_EVENT);
    }
}
