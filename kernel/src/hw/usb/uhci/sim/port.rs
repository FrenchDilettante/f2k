//! The simulated root hub's ports, modelled on the UHCI 1.1 specification's PORTSC (section
//! 2.1.7) and the USB 2.0 reset timing (section 7.1.7.5), not on the driver:
//!
//! - the real bit layout ([`crate::hw::usb::uhci::port`]): the change bits write-1-to-clear,
//!   Current Connect Status, Line Status and Low Speed Device Attached (bit 8) read-only, bit 7
//!   reading 1;
//! - Port Reset is not self-clearing: it stays set until software clears it, and the port is
//!   disabled while it is set; the line reads SE0 (both Line Status bits 0) during the reset;
//! - the simulated device comes out of reset only when the reset was held at least
//!   [`DEVICE_RESET_US`] of simulated time (advanced by the driver's waits, [`Sim`]'s `Delay`);
//! - a device plugged in with [`Sim::plug_device`] is reachable only through a port that is
//!   connected, properly reset, enabled, not in reset and not suspended: otherwise the schedule
//!   walker times its packets out ([`RootPorts::device_reachable`]);
//! - a full-speed device idles with D+ high (Line Status bit 4), a low-speed one with D- high (bit
//!   5) and bit 8 set.
//!
//! A test that never plugs a device keeps the device wired straight to the schedule (every
//! packet reaches it), as the transfer tests need; [`Sim::set_portsc`] preloads a register
//! without that model.

use std::vec::Vec;

use super::super::port::{
    PORTSC_CCS,
    PORTSC_CHANGE,
    PORTSC_CSC,
    PORTSC_LINE_DMINUS,
    PORTSC_LINE_DPLUS,
    PORTSC_LS,
    PORTSC_PE,
    PORTSC_PR,
    PORTSC_RESERVED_ONE,
    PORTSC_RW,
    PORTSC_SUSP,
};
use super::super::{portsc, ROOT_HUB_PORTS};
use super::Sim;

/// TDRSTR: the shortest root-port reset the simulated device accepts (USB 2.0 section 7.1.7.5,
/// 50 ms from a root port), in simulated microseconds.
pub const DEVICE_RESET_US: u64 = 50_000;

/// One simulated root port.
#[derive(Clone, Debug, Default)]
pub struct RootPort {
    /// The register's stored bits (bit 7 is added on every read).
    value: u16,
    /// When the current reset started (simulated µs), while Port Reset is set.
    reset_since: Option<u64>,
    /// The attached device saw a full-length reset since it was connected.
    reset_done: bool,
    /// How long each completed reset held Port Reset, in simulated µs, in order.
    holds: Vec<u64>,
}

impl RootPort {
    fn read(&self) -> u16 {
        let mut value = self.value | PORTSC_RESERVED_ONE;
        if value & PORTSC_PR != 0 {
            // The port drives SE0 while it resets the bus.
            value &= !(PORTSC_LINE_DPLUS | PORTSC_LINE_DMINUS);
        }
        value
    }

    fn write(&mut self, word: u16, now: u64) {
        let old = self.value;
        // The change bits clear where the write carries a 1; only the R/W bits take the
        // write; the read-only bits (connect, line, low speed) are the hardware's.
        let mut value = (old & !(word & PORTSC_CHANGE) & !PORTSC_RW) | (word & PORTSC_RW);
        match (old & PORTSC_PR != 0, value & PORTSC_PR != 0) {
            (false, true) => {
                self.reset_since = Some(now);
                self.reset_done = false;
            }
            (true, false) => {
                let hold = now - self.reset_since.take().unwrap_or(now);
                self.holds.push(hold);
                self.reset_done = old & PORTSC_CCS != 0 && hold >= DEVICE_RESET_US;
            }
            _ => {}
        }
        if value & PORTSC_PR != 0 {
            // A port in reset is disabled (by software's reset, so no enable change latches).
            value &= !PORTSC_PE;
        }
        self.value = value;
    }

    /// Whether a packet reaches the device behind this port.
    fn reachable(&self) -> bool {
        let value = self.value;
        value & PORTSC_CCS != 0
            && value & PORTSC_PE != 0
            && value & (PORTSC_PR | PORTSC_SUSP) == 0
            && self.reset_done
    }
}

/// The simulated root hub's ports, and which one the simulated device is plugged into.
#[derive(Clone, Debug, Default)]
pub struct RootPorts {
    ports: [RootPort; ROOT_HUB_PORTS as usize],
    /// The port the simulated device is behind; None when no test plugged one (the device is
    /// then wired straight to the schedule).
    device_port: Option<u8>,
}

impl RootPorts {
    /// PORTSC of `port` (1-based) as the controller reads it.
    pub(super) fn read(&self, port: u8) -> u16 {
        self.ports[port as usize - 1].read()
    }

    /// A PORTSC write to `port` (1-based) at simulated time `now`.
    pub(super) fn write(&mut self, port: u8, word: u16, now: u64) {
        self.ports[port as usize - 1].write(word, now);
    }

    /// Whether the simulated device's packets get through: always when none was plugged into a
    /// port, else only through that port when it is reset, enabled and running.
    pub(super) fn device_reachable(&self) -> bool {
        self.device_port
            .is_none_or(|port| self.ports[port as usize - 1].reachable())
    }

    /// The controller's reset (UHCI 1.1 section 2.1.1): HCRESET returns PORTSC bits 8 and 3:0
    /// to their reset values — the port disabled, its enable change clear, a connected device's
    /// connect change latched again — and keeps Port Reset, Resume Detect and Suspend; a global
    /// reset returns the whole register to its power-on state. Either way the device needs a new
    /// port reset before it is reachable.
    pub(super) fn controller_reset(&mut self, global: bool) {
        for port in &mut self.ports {
            let hardware =
                port.value & (PORTSC_CCS | PORTSC_LINE_DPLUS | PORTSC_LINE_DMINUS | PORTSC_LS);
            let kept = if global {
                port.reset_since = None;
                0
            } else {
                port.value & PORTSC_RW & !PORTSC_PE
            };
            let change = if hardware & PORTSC_CCS != 0 {
                PORTSC_CSC
            } else {
                0
            };
            port.value = hardware | kept | change;
            port.reset_done = false;
        }
    }
}

impl Sim {
    /// Preload one root-hub port's status/control register (the raw PORTSC bits; no device is
    /// modelled behind it).
    pub fn set_portsc(&mut self, port: u8, value: u16) {
        self.ports.ports[port as usize - 1].value = value;
    }

    /// Plug the simulated device into root port `port`: Current Connect Status and its change
    /// latch, the idle line (D+ for full speed, D- for low speed) and, for a low-speed device,
    /// bit 8. From here on the device's packets get through only when the port passes them.
    pub fn plug_device(&mut self, port: u8, low_speed: bool) {
        let line = if low_speed {
            PORTSC_LINE_DMINUS | PORTSC_LS
        } else {
            PORTSC_LINE_DPLUS
        };
        self.ports.ports[port as usize - 1] = RootPort {
            value: PORTSC_CCS | PORTSC_CSC | line,
            ..RootPort::default()
        };
        self.ports.device_port = Some(port);
    }

    /// How long each completed reset of `port` held Port Reset, in simulated µs.
    pub fn port_reset_holds(&self, port: u8) -> &[u64] {
        &self.ports.ports[port as usize - 1].holds
    }

    /// The PORTSC writes to root port `port`, in order.
    pub fn portsc_writes(&self, port: u8) -> Vec<u16> {
        self.writes
            .iter()
            .filter(|&&(offset, _)| offset == portsc(port))
            .map(|&(_, value)| value)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::delay::Delay;
    use super::super::super::Io;
    use super::*;

    const BASE: u16 = 0xC000;

    fn read(sim: &mut Sim, port: u8) -> u16 {
        sim.read_word(BASE + portsc(port))
    }

    fn write(sim: &mut Sim, port: u8, value: u16) {
        sim.out_word(BASE + portsc(port), value)
    }

    /// The read-only bits are the hardware's: a write of bit 8, the connect bit or the line
    /// bits changes nothing, and bit 7 always reads 1. The change bits clear on a 1 only.
    #[test]
    fn the_read_only_bits_ignore_writes_and_the_change_bits_clear_on_one() {
        let mut sim = Sim::new(BASE);
        assert_eq!(read(&mut sim, 1), PORTSC_RESERVED_ONE, "an empty port");
        write(&mut sim, 1, PORTSC_LS | PORTSC_CCS | PORTSC_LINE_DPLUS);
        assert_eq!(read(&mut sim, 1), PORTSC_RESERVED_ONE, "bit 8 is read-only");

        sim.plug_device(1, true);
        let plugged = PORTSC_CCS | PORTSC_CSC | PORTSC_LINE_DMINUS | PORTSC_LS;
        assert_eq!(read(&mut sim, 1), plugged | PORTSC_RESERVED_ONE);
        // A write of 0 keeps the read-only bits and the change latch.
        write(&mut sim, 1, 0);
        assert_eq!(read(&mut sim, 1), plugged | PORTSC_RESERVED_ONE);
        // A 1 in the change bit clears it.
        write(&mut sim, 1, PORTSC_CSC);
        assert_eq!(
            read(&mut sim, 1),
            plugged & !PORTSC_CSC | PORTSC_RESERVED_ONE
        );
    }

    /// Port Reset is not self-clearing: it reads set however often it is polled, the port is
    /// disabled and the line at SE0 meanwhile; the hold is measured in simulated time, and only
    /// a 50 ms hold brings the device out of reset.
    #[test]
    fn port_reset_holds_until_cleared_and_only_a_full_hold_resets_the_device() {
        let mut sim = Sim::new(BASE);
        sim.plug_device(1, false);
        write(&mut sim, 1, PORTSC_PE | PORTSC_PR);
        for _ in 0..100 {
            let value = read(&mut sim, 1);
            assert_ne!(value & PORTSC_PR, 0, "never self-clearing");
            assert_eq!(value & PORTSC_PE, 0, "disabled during the reset");
            assert_eq!(value & (PORTSC_LINE_DPLUS | PORTSC_LINE_DMINUS), 0, "SE0");
        }
        // Too short a hold: the device stays unreachable even once the port is enabled.
        sim.delay_us(10_000);
        write(&mut sim, 1, 0);
        write(&mut sim, 1, PORTSC_PE);
        assert!(!sim.ports.device_reachable(), "a 10 ms reset is not enough");
        // A full hold: reachable once enabled, not while suspended.
        write(&mut sim, 1, PORTSC_PR);
        sim.delay_us(50_000);
        write(&mut sim, 1, 0);
        assert!(!sim.ports.device_reachable(), "not enabled yet");
        write(&mut sim, 1, PORTSC_PE);
        assert!(sim.ports.device_reachable());
        write(&mut sim, 1, PORTSC_PE | PORTSC_SUSP);
        assert!(
            !sim.ports.device_reachable(),
            "a suspended port runs no transfers"
        );
        assert_eq!(sim.port_reset_holds(1), [10_000, 50_000]);
    }
}
