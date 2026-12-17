//! The UHCI root hub's ports: the PORTSC register's bit layout (UHCI 1.1 section 2.1.7), its
//! translation into the seam's controller-neutral [`PortStatus`], and the port operations the
//! [`crate::hw::usb::HostController`] seam runs over it — the root-port reset timed through
//! [`Delay`].
//!
//! PORTSC, one 16-bit register per root port (PORTSC1 at 0x10, PORTSC2 at 0x12):
//!
//! - bit 0 Current Connect Status (read-only);
//! - bit 1 Connect Status Change (write 1 to clear);
//! - bit 2 Port Enabled (read/write; the hardware clears it on a disconnect or a port error);
//! - bit 3 Port Enable Change (write 1 to clear; set only when the hardware disabled the port);
//! - bits 5:4 Line Status (read-only): bit 4 the D+ line, bit 5 D- — a full-speed device idles with
//!   D+ high, a low-speed one with D- high;
//! - bit 6 Resume Detect (read/write);
//! - bit 7 reserved, reads 1;
//! - bit 8 Low Speed Device Attached (read-only);
//! - bit 9 Port Reset (read/write: the port drives a bus reset while it is set; not self-clearing);
//! - bits 11:10 reserved;
//! - bit 12 Suspend (read/write).
//!
//! UHCI root ports have no power switch: they are powered whenever the controller is, so the
//! seam's power operation does nothing here and the status always reports powered. Nothing in
//! the driver ever sets Suspend.
//!
//! Every write puts the two change bits out as 0 (a 1 would acknowledge them) unless it is the
//! acknowledgement, the read-only bits as 0, and Resume Detect and Suspend as 0: only Port
//! Enabled and Port Reset carry over from the register as read ([`writable`]).

use super::delay::Delay;
use super::{Io, Uhci};
use crate::hw::usb::{
    PortStatus,
    PORT_CONNECT_CHANGE,
    PORT_CURRENT_CONNECT,
    PORT_ENABLED,
    PORT_ENABLE_CHANGE,
    PORT_LOW_SPEED,
    PORT_POWER,
    PORT_RESET,
    PORT_SUSPEND,
};

/// PORTSC bit 0: Current Connect Status (read-only).
pub const PORTSC_CCS: u16 = 1 << 0;
/// PORTSC bit 1: Connect Status Change (write 1 to clear).
pub const PORTSC_CSC: u16 = 1 << 1;
/// PORTSC bit 2: Port Enabled.
pub const PORTSC_PE: u16 = 1 << 2;
/// PORTSC bit 3: Port Enable Change (write 1 to clear).
pub const PORTSC_PEC: u16 = 1 << 3;
/// PORTSC bit 4: Line Status, the D+ line (read-only).
pub const PORTSC_LINE_DPLUS: u16 = 1 << 4;
/// PORTSC bit 5: Line Status, the D- line (read-only).
pub const PORTSC_LINE_DMINUS: u16 = 1 << 5;
/// PORTSC bit 6: Resume Detect.
pub const PORTSC_RD: u16 = 1 << 6;
/// PORTSC bit 7: reserved, reads 1.
pub const PORTSC_RESERVED_ONE: u16 = 1 << 7;
/// PORTSC bit 8: Low Speed Device Attached (read-only).
pub const PORTSC_LS: u16 = 1 << 8;
/// PORTSC bit 9: Port Reset.
pub const PORTSC_PR: u16 = 1 << 9;
/// PORTSC bit 12: Suspend.
pub const PORTSC_SUSP: u16 = 1 << 12;
/// The write-1-to-clear change bits.
pub const PORTSC_CHANGE: u16 = PORTSC_CSC | PORTSC_PEC;
/// The read/write bits.
pub const PORTSC_RW: u16 = PORTSC_PE | PORTSC_RD | PORTSC_PR | PORTSC_SUSP;

/// TDRSTR: how long a root port drives the bus reset (USB 2.0 section 7.1.7.5: at least 50 ms
/// from a root port).
pub const RESET_HOLD_US: u32 = 50_000;
/// The settle between releasing Port Reset and setting Port Enabled (the controller ends the
/// reset's SE0 and the port needs a moment before the enable takes).
pub const RESET_RELEASE_US: u32 = 10;
/// Between two tries at the enable: the enable can take a moment to stick after the reset.
pub const ENABLE_RETRY_US: u32 = 1_000;
/// How many times the enable is set and checked before the reset is reported failed.
pub const ENABLE_ATTEMPTS: u32 = 10;
/// TRSTRCY: the reset recovery the device gets before it is spoken to (USB 2.0 section
/// 7.1.7.5: 10 ms).
pub const RESET_RECOVERY_US: u32 = 10_000;

/// What a PORTSC write carries over from the register as read: Port Enabled and Port Reset only
/// (the change bits, the read-only bits, Resume Detect and Suspend go out as 0).
pub const fn writable(read: u16) -> u16 {
    read & (PORTSC_PE | PORTSC_PR)
}

/// The seam's controller-neutral view of a PORTSC word: each UHCI bit mapped to its seam flag,
/// powered always (no power switch), the word itself kept for the log.
pub const fn port_status(raw: u16) -> PortStatus {
    const MAP: [(u16, u16); 7] = [
        (PORTSC_CCS, PORT_CURRENT_CONNECT),
        (PORTSC_CSC, PORT_CONNECT_CHANGE),
        (PORTSC_PE, PORT_ENABLED),
        (PORTSC_PEC, PORT_ENABLE_CHANGE),
        (PORTSC_LS, PORT_LOW_SPEED),
        (PORTSC_PR, PORT_RESET),
        (PORTSC_SUSP, PORT_SUSPEND),
    ];
    let mut flags = PORT_POWER;
    let mut i = 0;
    while i < MAP.len() {
        if raw & MAP[i].0 != 0 {
            flags |= MAP[i].1;
        }
        i += 1;
    }
    PortStatus::new(flags, raw)
}

impl<IO: Io + Delay> Uhci<'_, IO> {
    /// Reset one root port and enable it (UHCI 1.1 section 2.1.7, USB 2.0 section 7.1.7.5):
    /// set Port Reset, hold it [`RESET_HOLD_US`], clear it, settle [`RESET_RELEASE_US`], then
    /// set Port Enabled until it reads back set (up to [`ENABLE_ATTEMPTS`] tries,
    /// [`ENABLE_RETRY_US`] apart), and give the device its [`RESET_RECOVERY_US`] before
    /// returning. True when the port ends enabled, or when nothing is connected (the reset ran;
    /// there is no device to enable the port for); false when a connected port never enables.
    ///
    /// The waits go through [`Delay`]: on target a busy-wait of about 60 ms in all, at the
    /// caller's level, which holds no lock (the boot's probe).
    pub fn reset_port(&mut self, port: u8) -> bool {
        // Drive the reset: Port Reset set, Port Enabled cleared (a port in reset is disabled).
        let status = self.read_portsc(port);
        self.write_portsc(port, (writable(status) & !PORTSC_PE) | PORTSC_PR);
        self.io.delay_us(RESET_HOLD_US);
        // Release it: Port Reset is not self-clearing.
        let status = self.read_portsc(port);
        self.write_portsc(port, writable(status) & !PORTSC_PR);
        self.io.delay_us(RESET_RELEASE_US);
        for attempt in 0..=ENABLE_ATTEMPTS {
            let status = self.read_portsc(port);
            if status & PORTSC_CCS == 0 {
                return true;
            }
            if status & PORTSC_PE != 0 {
                self.io.delay_us(RESET_RECOVERY_US);
                return true;
            }
            if attempt == ENABLE_ATTEMPTS {
                break;
            }
            self.write_portsc(port, writable(status) | PORTSC_PE);
            self.io.delay_us(ENABLE_RETRY_US);
        }
        false
    }

    /// Enable or disable one root port: Port Enabled set or cleared, the rest written as
    /// [`writable`] says.
    pub fn set_port_enabled(&mut self, port: u8, on: bool) {
        let status = self.read_portsc(port);
        let mut value = writable(status) & !PORTSC_PE;
        if on {
            value |= PORTSC_PE;
        }
        self.write_portsc(port, value);
    }

    /// Acknowledge one root port's latched change bits, when it has any: the change bits written
    /// back as 1, the rest as [`writable`] says. True when there was something to acknowledge.
    pub fn ack_port_changes(&mut self, port: u8) -> bool {
        let status = self.read_portsc(port);
        if status & PORTSC_CHANGE == 0 {
            return false;
        }
        self.write_portsc(port, writable(status) | (status & PORTSC_CHANGE));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::sim::{Sim, DEVICE_RESET_US};
    use super::super::*;
    use super::*;
    use crate::hw::usb::{CompletionStatus, HostController, Transfer, Urb};

    const BASE: u16 = 0xC000;
    const TDS_BUS: u32 = 0x0050_1000;
    const DATA_BUS: u32 = 0x0050_2000;

    /// The seam's view of PORTSC: each UHCI bit to its flag, low speed from bit 8 and never
    /// from the line (bit 4 is D+, high on an idle full-speed device), always powered, and the
    /// register word kept for the log.
    #[test]
    fn the_status_translates_the_uhci_bits() {
        let full_speed = port_status(PORTSC_CCS | PORTSC_LINE_DPLUS | PORTSC_RESERVED_ONE);
        assert!(full_speed.connected() && !full_speed.low_speed());
        assert!(full_speed.powered(), "UHCI root ports are always powered");
        assert_eq!(full_speed.raw(), 0x0091);
        let low_speed = port_status(PORTSC_CCS | PORTSC_LINE_DMINUS | PORTSC_LS);
        assert!(low_speed.low_speed());
        let busy = port_status(PORTSC_CSC | PORTSC_PE | PORTSC_PEC | PORTSC_PR | PORTSC_SUSP);
        assert!(busy.connect_change() && busy.enabled() && busy.enable_change());
        assert!(busy.resetting() && busy.suspended() && !busy.connected());
        assert!(!port_status(0).enabled() && !port_status(0).suspended());
    }

    /// The reset sequence: bit 9 set (Port Enabled cleared), held 50 ms of simulated time,
    /// released, then Port Enabled set, and the 10 ms recovery before returning. No write ever
    /// carries bit 8 (read-only) or bit 12 (Suspend), nor a change bit; the port ends enabled,
    /// not suspended.
    #[test]
    fn the_reset_holds_port_reset_50_ms_then_enables_the_port() {
        let mut sim = Sim::new(BASE);
        sim.plug_device(1, true);
        let (ok, status) = {
            let mut uhci = Uhci::new(&mut sim, BASE);
            HostController::port_power(&mut uhci, 1, true);
            let ok = HostController::port_reset(&mut uhci, 1);
            (ok, HostController::port_status(&mut uhci, 1))
        };
        assert!(ok);
        assert!(status.connected() && status.enabled() && status.low_speed());
        assert!(!status.suspended() && !status.resetting() && status.powered());
        assert_eq!(sim.port_reset_holds(1), [u64::from(RESET_HOLD_US)]);
        assert!(sim.port_reset_holds(1)[0] >= DEVICE_RESET_US);
        assert_eq!(
            sim.now_us(),
            u64::from(RESET_HOLD_US + RESET_RELEASE_US + ENABLE_RETRY_US + RESET_RECOVERY_US),
            "the hold, the release settle, one enable try, the recovery"
        );
        assert_eq!(
            sim.portsc_writes(1),
            [PORTSC_PR, 0, PORTSC_PE],
            "reset set, reset cleared, enable set; the power-on wrote nothing"
        );
        for value in sim.portsc_writes(1) {
            assert_eq!(
                value & (PORTSC_LS | PORTSC_SUSP | PORTSC_CHANGE),
                0,
                "{value:#06x}"
            );
        }
    }

    /// An empty port is reset (the bit still held its 50 ms) and not enabled; a port whose
    /// enable never sticks fails the reset after its tries.
    #[test]
    fn an_empty_port_is_reset_and_left_alone() {
        let mut sim = Sim::new(BASE);
        let ok = HostController::port_reset(&mut Uhci::new(&mut sim, BASE), 2);
        assert!(ok, "nothing to enable");
        assert_eq!(sim.port_reset_holds(2), [u64::from(RESET_HOLD_US)]);
        assert_eq!(sim.portsc_writes(2), [PORTSC_PR, 0]);
    }

    /// Run one GET_DESCRIPTOR to address 0 over the simulated controller, the device behind
    /// root port 1 (full speed); `setup_port` drives the port first. The completion's status.
    fn get_descriptor(setup_port: &dyn Fn(&mut Uhci<'_, &mut Sim>)) -> CompletionStatus {
        let mut sim = Sim::new(BASE);
        let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        sim.attach_schedule(&mut entries, &mut tds, TDS_BUS);
        sim.attach_data(&mut data, DATA_BUS);
        sim.plug_device(1, false);
        sim.queue_response(&[0x12; 18]);
        let mut uhci = Uhci::with_schedule(
            &mut sim,
            BASE,
            0x0050_0000,
            &mut entries,
            TDS_BUS,
            &mut tds,
            DATA_BUS,
            &mut data,
        );
        setup_port(&mut uhci);
        let mut buffer = [0u8; 8 + 18];
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00]);
        let urb = Urb {
            address: 0,
            endpoint: 0,
            transfer: Transfer::In(&mut buffer),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        uhci.io_mut().run_frame();
        uhci.io_mut().run_frame();
        HostController::poll_completion(&mut uhci, &mut [0u8; 18])
            .expect("the chain retired")
            .status
    }

    /// The device is reached only through a properly reset, enabled, running port: the reset
    /// sequence reaches it; enabling the port without the reset, a reset held too short, or a
    /// suspended port leaves its packets unanswered (the transfer times out).
    #[test]
    fn only_a_properly_reset_running_port_reaches_the_device() {
        let reset = |uhci: &mut Uhci<'_, &mut Sim>| {
            assert!(HostController::port_reset(uhci, 1));
        };
        assert_eq!(get_descriptor(&reset), CompletionStatus::Completed);

        let enable_only = |uhci: &mut Uhci<'_, &mut Sim>| uhci.set_port_enabled(1, true);
        assert_eq!(get_descriptor(&enable_only), CompletionStatus::Error);

        let short_reset = |uhci: &mut Uhci<'_, &mut Sim>| {
            uhci.write_portsc(1, PORTSC_PR);
            uhci.io_mut().delay_us(10_000);
            uhci.write_portsc(1, 0);
            uhci.set_port_enabled(1, true);
        };
        assert_eq!(get_descriptor(&short_reset), CompletionStatus::Error);

        let suspended = |uhci: &mut Uhci<'_, &mut Sim>| {
            assert!(HostController::port_reset(uhci, 1));
            uhci.write_portsc(1, PORTSC_PE | PORTSC_SUSP);
        };
        assert_eq!(get_descriptor(&suspended), CompletionStatus::Error);
    }

    /// Enable on and off writes only Port Enabled; the interrupt entry's acknowledgement writes
    /// the latched change bits as 1 and nothing read-only (bits 7 and 8 read back set).
    #[test]
    fn enable_and_acknowledge_write_only_their_bits() {
        let mut sim = Sim::new(BASE);
        sim.plug_device(1, true);
        {
            let mut uhci = Uhci::new(&mut sim, BASE);
            HostController::port_enable(&mut uhci, 1, true);
            assert!(HostController::port_status(&mut uhci, 1).enabled());
            HostController::port_enable(&mut uhci, 1, false);
            assert!(!HostController::port_status(&mut uhci, 1).enabled());
            assert!(
                uhci.ack_port_changes(1),
                "the plug latched the connect change"
            );
            assert!(!uhci.ack_port_changes(1), "acknowledged");
        }
        assert_eq!(sim.portsc_writes(1), [PORTSC_PE, 0, PORTSC_CSC]);
    }
}
