// Not yet wired into a caller; consumed as the slices land.
#![allow(dead_code)]
//! The interrupt handoff: the latch the service routine fills for the waiting caller, and the
//! completion wait the caller blocks in.

use core::sync::atomic::{AtomicU32, Ordering};

use super::regs::STATUS;
use crate::hal::Io;

/// What the service routine hands the waiting caller: the status its acknowledging read saw, and
/// whether a wait was armed for it.
///
/// The service routine runs at the disk's level under its interrupt object's lock, on whichever
/// processor takes the interrupt; the caller runs at the passive level, on its own. So the armed
/// mark and the status are one word, changed by single atomic operations: the routine's one
/// exchange both disarms and leaves the status (release, so a caller that sees the wait fired sees
/// the status with it), and the caller's reads acquire. An arm, a disarm and the routine can then
/// interleave in any order, on the same processor or on two, and the caller still reads the status
/// of the interrupt that disarmed it. The counters are statistics, counted relaxed.
pub struct Latch {
    /// [`ARMED`] while a wait expects the interrupt; otherwise the status the last serviced
    /// interrupt acknowledged (0 after an arm and a disarm).
    state: AtomicU32,
    serviced: AtomicU32,
    unsolicited: AtomicU32,
}

/// The latch's armed mark, above the status byte.
const ARMED: u32 = 1 << 8;

impl Latch {
    pub const fn new() -> Self {
        Latch {
            state: AtomicU32::new(0),
            serviced: AtomicU32::new(0),
            unsolicited: AtomicU32::new(0),
        }
    }

    /// Expect the next interrupt. Armed before the write that can trigger it: the command write,
    /// or the drain whose last word starts the next sector. The status reads 0 until it fires.
    pub fn arm(&self) {
        self.state.store(ARMED, Ordering::Release);
    }

    /// Stop expecting it (a wait that gave up). A status the routine left meanwhile stays.
    pub fn disarm(&self) {
        self.state.fetch_and(!ARMED, Ordering::AcqRel);
    }

    /// Whether the armed interrupt has been serviced.
    pub fn fired(&self) -> bool {
        self.state.load(Ordering::Acquire) & ARMED == 0
    }

    /// The service routine's body: read the status register once, which acknowledges INTRQ, and
    /// record it for an armed wait. Returns whether a waiter is owed its completion (the routine
    /// defers it); an interrupt nobody armed for is acknowledged and counted, nothing more.
    pub fn service<IoT: Io>(&self, io: &mut IoT, base: u16) -> bool {
        let status = io.read(base + STATUS);
        // The disarm and the status in one step, and only for an armed wait: an unsolicited
        // interrupt leaves the last status as it was.
        let claimed = self
            .state
            .compare_exchange(
                ARMED,
                u32::from(status),
                Ordering::AcqRel,
                Ordering::Relaxed,
            )
            .is_ok();
        if claimed {
            self.serviced.fetch_add(1, Ordering::Relaxed);
        } else {
            self.unsolicited.fetch_add(1, Ordering::Relaxed);
        }
        claimed
    }

    /// The status the last serviced interrupt acknowledged.
    pub fn status(&self) -> u8 {
        (self.state.load(Ordering::Acquire) & 0xFF) as u8
    }

    /// Interrupts that completed an armed wait.
    pub fn serviced(&self) -> u32 {
        self.serviced.load(Ordering::Relaxed)
    }

    /// Interrupts that arrived with nothing armed.
    pub fn unsolicited(&self) -> u32 {
        self.unsolicited.load(Ordering::Relaxed)
    }
}

/// How a caller blocks until its armed interrupt has been serviced and the completion delivered.
/// The kernel blocks on the driver's completion event; the host tests deliver the simulated
/// channel's interrupt here, which is why the port access and the latch are passed in.
pub trait Completion<IoT: Io> {
    /// Block until the armed interrupt's completion arrives; false if it did not within the
    /// wait's bound.
    fn wait(&mut self, io: &mut IoT, latch: &Latch) -> bool;
}

#[cfg(test)]
mod tests {
    use super::super::regs::{COMMAND, DRQ, IDENTIFY_DEVICE, PRIMARY_BASE, PRIMARY_CONTROL};
    use super::super::sim::{SimChannel, DISK};
    use super::*;

    /// An interrupt with nothing armed is acknowledged and counted, and owes nobody a completion.
    #[test]
    fn an_unsolicited_interrupt_is_acknowledged_and_counted() {
        let mut sim = SimChannel::with_disk(DISK);
        sim.out(PRIMARY_CONTROL, 0);
        sim.out(PRIMARY_BASE + COMMAND, IDENTIFY_DEVICE);
        let latch = Latch::new();
        assert!(!latch.service(&mut sim, PRIMARY_BASE));
        assert!(!sim.line());
        assert_eq!((latch.serviced(), latch.unsolicited()), (0, 1));

        latch.arm();
        sim.out(PRIMARY_BASE + COMMAND, 0x00); // ignored: DRQ is set
        sim.intrq = true;
        assert!(latch.service(&mut sim, PRIMARY_BASE));
        assert!(latch.fired());
        assert_eq!(
            latch.status() & DRQ,
            DRQ,
            "the acknowledged status is recorded"
        );
    }

    /// A wait that gave up is not completed by the interrupt that arrives after it: the late
    /// interrupt is unsolicited, and the status stays the arm's 0. A re-arm expects the next.
    #[test]
    fn an_interrupt_after_a_disarm_is_unsolicited() {
        let mut sim = SimChannel::with_disk(DISK);
        sim.out(PRIMARY_CONTROL, 0);
        let latch = Latch::new();
        latch.arm();
        assert!(!latch.fired());
        latch.disarm();
        assert!(latch.fired());
        sim.out(PRIMARY_BASE + COMMAND, IDENTIFY_DEVICE);
        assert!(!latch.service(&mut sim, PRIMARY_BASE));
        assert_eq!((latch.status(), latch.unsolicited()), (0, 1));

        latch.arm();
        sim.intrq = true;
        assert!(latch.service(&mut sim, PRIMARY_BASE));
        assert!(latch.fired());
        assert_eq!(latch.status() & DRQ, DRQ);
        assert_eq!(latch.serviced(), 1);
    }
}
