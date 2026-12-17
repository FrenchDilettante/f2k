//! The controller's reset and its health: the sequence that takes a UHCI function from whatever
//! state the firmware left it in to halted with every register at its default (UHCI 1.1 section
//! 2.1.1), and the check that tells a halted or failed controller from a slow transfer.
//!
//! The reset ([`Uhci::reset_controller`]), every wait timed through [`Delay`]:
//!
//! 1. Run/Stop cleared, and USBSTS polled until HCHalted is set — the controller finishes the
//!    current transaction and halts, within a frame; the poll gives up after [`HALT_TIMEOUT_US`]
//!    and the sequence goes on (the global reset halts it anyway);
//! 2. the global reset: GRESET set alone, held [`GRESET_HOLD_US`] (the spec's minimum, 10 ms; the
//!    bit is not self-clearing), cleared by software, then [`GRESET_RECOVERY_US`] for the devices
//!    the bus reset reached (Linux's old `reset_hc` waited the same);
//! 3. the host controller reset: HCRESET written alone and polled until the controller clears it,
//!    for up to [`HCRESET_TIMEOUT_US`] — it leaves every register at its default: USBCMD 0, USBSTS
//!    HCHalted, USBINTR 0, FRNUM 0, FRBASEADD 0, SOFMOD 0x40, the ports disabled.
//!
//! The configuration that follows is the bring-up's ([`super::bring_up`]); [`Uhci::run`] ends it
//! with Run/Stop, Configure Flag and MAXP (64-byte full-speed bandwidth reclamation packets, as
//! Linux sets them) in one write. SOFMOD keeps its default (a 1 ms frame).
//!
//! The waits busy-wait on the boot thread at its own level, holding no lock (the probe runs them,
//! like the root-port reset's): nothing here assumes one processor, and the PCI configuration
//! accesses of the take-over ([`super::handoff`]) take the configuration lock per access.
//!
//! The health check ([`Uhci::check_health`]): a controller that should be running reads HCHalted,
//! Host System Error or Host Controller Process Error in USBSTS when it has stopped, and a
//! transfer polled on it would never complete. The check reports the fault, logs it the first
//! time it is seen, and the transfer poll fails the transfer with it.

use core::fmt;

use super::delay::Delay;
use super::*;

/// How long the halt may take after Run/Stop is cleared: the controller halts at the end of the
/// current transaction, within its 1 ms frame; ten frames is generous.
pub const HALT_TIMEOUT_US: u32 = 10_000;
/// Between two reads of USBSTS while waiting for HCHalted.
pub const HALT_POLL_US: u32 = 100;
/// How long GRESET is held: UHCI 1.1 section 2.1.1, at least 10 ms (the USB reset's TDRST).
pub const GRESET_HOLD_US: u32 = 10_000;
/// After GRESET is cleared: the reset recovery of the devices the global reset reached (USB 2.0
/// section 7.1.7.5's TRSTRCY, 10 ms).
pub const GRESET_RECOVERY_US: u32 = 10_000;
/// How long the controller may take to clear HCRESET (Linux checks once after 5 µs; a real
/// controller is done in microseconds).
pub const HCRESET_TIMEOUT_US: u32 = 10_000;
/// Between two reads of USBCMD while waiting for HCRESET to clear.
pub const HCRESET_POLL_US: u32 = 10;

/// What is wrong with a controller that should be running, from USBSTS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// USBSTS bit 3: a PCI error on one of the controller's own accesses (master or target
    /// abort, parity); the controller cleared Run/Stop and halted.
    HostSystemError,
    /// USBSTS bit 4: the controller found the schedule inconsistent (a TD with an invalid PID,
    /// say); it cleared Run/Stop and halted.
    ProcessError,
    /// USBSTS bit 5 alone: the controller is halted (Run/Stop cleared, by software or a fault
    /// whose status bit was already acknowledged).
    Halted,
}

impl Fault {
    /// The fault USBSTS `status` reports, if any; the error bits take precedence over the halt
    /// they cause.
    pub const fn from_status(status: u16) -> Option<Fault> {
        if status & STS_HOST_SYSTEM_ERROR != 0 {
            Some(Fault::HostSystemError)
        } else if status & STS_PROCESS_ERROR != 0 {
            Some(Fault::ProcessError)
        } else if status & STS_HCHALTED != 0 {
            Some(Fault::Halted)
        } else {
            None
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Fault::HostSystemError => "host system error",
            Fault::ProcessError => "host controller process error",
            Fault::Halted => "halted",
        })
    }
}

impl<IO: Io + Delay> Uhci<'_, IO> {
    /// Poll `done` every `step_us` until it holds or `timeout_us` has passed; whether it held.
    fn wait_until(&mut self, timeout_us: u32, step_us: u32, done: fn(&mut Self) -> bool) -> bool {
        let mut waited = 0;
        loop {
            if done(self) {
                return true;
            }
            if waited >= timeout_us {
                return false;
            }
            self.io.delay_us(step_us);
            waited += step_us;
        }
    }

    /// Whether USBSTS reads HCHalted.
    pub fn is_halted(&mut self) -> bool {
        self.status() & STS_HCHALTED != 0
    }

    /// Halt the controller: Run/Stop cleared, then HCHalted awaited for up to
    /// [`HALT_TIMEOUT_US`]. False when it never halted.
    pub fn halt(&mut self) -> bool {
        let command = self.command() & !CMD_RUN;
        self.write(USBCMD, command);
        self.wait_until(HALT_TIMEOUT_US, HALT_POLL_US, Self::is_halted)
    }

    /// The global reset: GRESET set alone, held [`GRESET_HOLD_US`], cleared, then
    /// [`GRESET_RECOVERY_US`] of recovery.
    pub fn global_reset(&mut self) {
        self.write(USBCMD, CMD_GRESET);
        self.io.delay_us(GRESET_HOLD_US);
        self.write(USBCMD, 0);
        self.io.delay_us(GRESET_RECOVERY_US);
    }

    /// The host controller reset: HCRESET written, then polled until the controller clears it,
    /// for up to [`HCRESET_TIMEOUT_US`]. False when it never clears (a dead controller).
    pub fn host_reset(&mut self) -> bool {
        self.write(USBCMD, CMD_HCRESET);
        self.wait_until(HCRESET_TIMEOUT_US, HCRESET_POLL_US, |uhci| {
            uhci.command() & CMD_HCRESET == 0
        })
    }

    /// The whole reset, each step reported: halt (and wait for it), the global reset, the host
    /// controller reset. False when the host controller reset never completes.
    pub fn reset_controller(&mut self, report: &mut dyn FnMut(Step)) -> bool {
        // A controller that never halts is still reset: the global reset stops it.
        self.halt();
        report(Step::Halted);
        self.global_reset();
        report(Step::GlobalReset);
        let completed = self.host_reset();
        report(Step::HostReset { completed });
        completed
    }

    /// Start the configured controller: Run/Stop, Configure Flag and MAXP (64-byte packets)
    /// in one write.
    pub fn run(&mut self) {
        self.write(USBCMD, CMD_RUN | CMD_CONFIGURE | CMD_MAXP);
    }

    /// The controller's health: the fault USBSTS reports, if any (only meaningful once the
    /// controller was started). The first fault seen is logged; every call reports it.
    pub fn check_health(&mut self) -> Result<(), Fault> {
        let status = self.status();
        let Some(fault) = Fault::from_status(status) else {
            return Ok(());
        };
        if !self.fault_logged {
            self.fault_logged = true;
            crate::klog!(
                File,
                "usb",
                "usb: UHCI at {:#06x} {fault} (usbsts {status:#06x}): its transfers fail",
                self.base
            );
        }
        Err(fault)
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::super::sim::Sim;
    use super::*;

    const BASE: u16 = 0xC000;

    /// The reset sequence alone over a controller the firmware left running: the halt is
    /// awaited (the simulated controller takes 700 µs to halt), GRESET is held 10 ms and cleared
    /// by software before HCRESET is written, and the registers end at their defaults.
    #[test]
    fn the_reset_halts_holds_greset_then_resets_the_host_controller() {
        let mut sim = Sim::new(BASE);
        sim.regs[USBCMD as usize / 2] = CMD_RUN | CMD_CONFIGURE;
        sim.regs[SOFMOD as usize / 2] = 0x22;
        sim.halt_delay_us = 700;
        let mut steps = Vec::new();
        assert!(Uhci::new(&mut sim, BASE).reset_controller(&mut |step| steps.push(step)));
        assert_eq!(
            steps,
            [
                Step::Halted,
                Step::GlobalReset,
                Step::HostReset { completed: true }
            ]
        );

        // GRESET went out once, after the halt was seen, and was held at least 10 ms.
        assert_eq!(sim.greset_holds.len(), 1);
        let (start, hold) = sim.greset_holds[0];
        assert!(start >= 700, "GRESET at {start} µs, before the halt");
        assert!(hold >= u64::from(GRESET_HOLD_US), "held {hold} µs");

        // USBCMD's writes: Run/Stop cleared, GRESET alone, GRESET cleared, HCRESET alone.
        let commands: Vec<u16> = sim
            .writes
            .iter()
            .filter(|&&(offset, _)| offset == USBCMD)
            .map(|&(_, value)| value)
            .collect();
        assert_eq!(commands, [CMD_CONFIGURE, CMD_GRESET, 0, CMD_HCRESET]);

        // Every register at its default.
        assert_eq!(sim.regs[USBCMD as usize / 2], 0);
        assert_eq!(sim.regs[USBSTS as usize / 2], STS_HCHALTED);
        assert_eq!(sim.regs[USBINTR as usize / 2], 0);
        assert_eq!(sim.regs[FRNUM as usize / 2], 0);
        assert_eq!(sim.read_dword(BASE + FRLISTBASE), 0);
        assert_eq!(sim.regs[SOFMOD as usize / 2], 0x40);
    }

    /// The halt wait is bounded by time: a controller that never halts is waited for
    /// [`HALT_TIMEOUT_US`] and no longer, and the reset still goes ahead.
    #[test]
    fn the_halt_wait_is_bounded_by_time() {
        let mut sim = Sim::new(BASE);
        sim.regs[USBCMD as usize / 2] = CMD_RUN;
        sim.halt_delay_us = u64::MAX / 2;
        assert!(!Uhci::new(&mut sim, BASE).halt());
        assert_eq!(sim.now_us(), u64::from(HALT_TIMEOUT_US));
        assert!(Uhci::new(&mut sim, BASE).reset_controller(&mut |_| {}));
    }

    /// A GRESET held short of 10 ms does not take: the simulated controller keeps its
    /// registers (the model the reset's hold is checked against).
    #[test]
    fn a_short_greset_does_not_take() {
        let mut sim = Sim::new(BASE);
        sim.regs[SOFMOD as usize / 2] = 0x22;
        {
            let mut uhci = Uhci::new(&mut sim, BASE);
            uhci.write(USBCMD, CMD_GRESET);
            uhci.io_mut().delay_us(GRESET_HOLD_US - 1);
            uhci.write(USBCMD, 0);
        }
        assert_eq!(sim.regs[SOFMOD as usize / 2], 0x22, "not reset");
        assert_eq!(sim.greset_holds, [(0, u64::from(GRESET_HOLD_US) - 1)]);
    }

    /// A stuck HCRESET is polled for [`HCRESET_TIMEOUT_US`] of time, not a count of reads.
    #[test]
    fn a_stuck_host_reset_gives_up_after_its_time_bound() {
        let mut sim = Sim::new(BASE);
        sim.stuck_reset = true;
        assert!(!Uhci::new(&mut sim, BASE).host_reset());
        assert_eq!(sim.now_us(), u64::from(HCRESET_TIMEOUT_US));
    }

    /// The health check: a running controller is healthy; a halted one, or one reporting a host
    /// system or process error, fails at once with the fault — the error bits ahead of the halt
    /// they cause — and the fault is logged only the first time.
    #[test]
    fn a_halted_or_failed_controller_is_reported() {
        let mut sim = Sim::new(BASE);
        let mut uhci = Uhci::new(&mut sim, BASE);
        uhci.run();
        assert_eq!(uhci.check_health(), Ok(()));
        assert!(!uhci.fault_logged);

        uhci.write(USBCMD, 0);
        assert_eq!(uhci.check_health(), Err(Fault::Halted));
        assert!(uhci.fault_logged, "logged");
        assert_eq!(uhci.check_health(), Err(Fault::Halted), "still reported");

        for (status, fault) in [
            (STS_HOST_SYSTEM_ERROR | STS_HCHALTED, Fault::HostSystemError),
            (STS_PROCESS_ERROR | STS_HCHALTED, Fault::ProcessError),
            (STS_PROCESS_ERROR, Fault::ProcessError),
            (STS_HCHALTED | STS_USBINT, Fault::Halted),
        ] {
            assert_eq!(Fault::from_status(status), Some(fault), "{status:#x}");
        }
        assert_eq!(
            Fault::from_status(STS_USBINT | STS_USBERR | STS_RESUME),
            None
        );
    }
}
