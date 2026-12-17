//! The simulated register file: sixteen 16-bit registers at `base` (the I/O BAR4 block), reached
//! through [`Io`], with every word/dword write logged in [`Sim::writes`]. The root ports' PORTSC
//! registers are the port model's ([`super::port`]): their reads and writes go there.
//!
//! The controller's own reset and run model, after UHCI 1.1 section 2.1:
//!
//! - GRESET is not self-clearing: software sets it and clears it, and the global reset takes only
//!   when it was held at least [`GRESET_HOLD_US`] of simulated time (each hold is logged in
//!   [`Sim::greset_holds`]);
//! - HCRESET is self-clearing (on the next read of USBCMD, unless [`Sim::stuck_reset`] holds it)
//!   and, like a full global reset, returns every register to its default: USBCMD 0, USBSTS
//!   HCHalted, USBINTR 0, FRNUM 0, FRBASEADD 0, SOFMOD 0x40, the ports as
//!   [`super::port::RootPorts::controller_reset`] leaves them;
//! - HCHalted follows Run/Stop: it clears when Run/Stop is set and sets [`Sim::halt_delay_us`]
//!   after Run/Stop is cleared (the controller finishing its frame); it is read-only;
//! - USBSTS's other bits are write-1-to-clear;
//! - FRBASEADD is 4 KiB aligned: bits 11:0 do not take a write;
//! - once reset, the controller runs the schedule ([`Sim::schedule_runs`]) only while Run/Stop is
//!   set and FRBASEADD was written since the reset. A Sim nothing has reset stands for a controller
//!   the firmware left running, so the schedule tests that skip the bring-up run.

use super::super::reset::GRESET_HOLD_US;
use super::super::*;
use super::Sim;

/// SOFMOD's default: 64, a 1 ms frame of 12,000 full-speed bit times.
pub const SOFMOD_DEFAULT: u16 = 0x40;

/// The reset and run model's state.
#[derive(Default)]
pub(super) struct State {
    /// When GRESET was set, while it is.
    greset_since: Option<u64>,
    /// When the controller reads halted, after Run/Stop was cleared and before it has halted.
    halt_at: Option<u64>,
    /// The controller was reset since the Sim was made.
    reset: bool,
    /// FRBASEADD was written since the last reset.
    frame_list_set: bool,
}

impl Sim {
    fn index(&self, port: u16) -> usize {
        ((port - self.base) / 2) as usize
    }

    /// The root port (1-based) whose PORTSC sits at I/O `port`, if it is one.
    fn root_port(&self, port: u16) -> Option<u8> {
        let first = self.base + PORTSC;
        let end = first + 2 * u16::from(ROOT_HUB_PORTS);
        (first..end)
            .contains(&port)
            .then(|| ((port - first) / 2) as u8 + 1)
    }

    /// Whether the controller walks the schedule: always before anything reset it, else only
    /// while it is running over a frame list set since the reset.
    pub(super) fn schedule_runs(&self) -> bool {
        !self.state.reset
            || (self.regs[USBCMD as usize / 2] & CMD_RUN != 0 && self.state.frame_list_set)
    }

    /// Every register back to its default (HCRESET, or a full global reset).
    fn reset_registers(&mut self, global: bool) {
        self.regs[USBCMD as usize / 2] = 0;
        self.regs[USBSTS as usize / 2] = STS_HCHALTED;
        self.regs[USBINTR as usize / 2] = 0;
        self.regs[FRNUM as usize / 2] = 0;
        self.regs[FRLISTBASE as usize / 2] = 0;
        self.regs[FRLISTBASE as usize / 2 + 1] = 0;
        self.regs[SOFMOD as usize / 2] = SOFMOD_DEFAULT;
        self.ports.controller_reset(global);
        self.state.halt_at = None;
        self.state.reset = true;
        self.state.frame_list_set = false;
    }

    /// A write of USBCMD: the global reset's hold, the host controller reset, and Run/Stop.
    fn write_command(&mut self, word: u16) {
        if word & CMD_GRESET != 0 {
            self.state.greset_since.get_or_insert(self.now_us);
        } else if let Some(since) = self.state.greset_since.take() {
            let hold = self.now_us - since;
            self.greset_holds.push((since, hold));
            if hold >= u64::from(GRESET_HOLD_US) {
                self.reset_registers(true);
                return;
            }
        }
        if word & CMD_HCRESET != 0 {
            if !self.stuck_reset {
                self.reset_registers(false);
            }
            // Set until the next read sees the reset done (or forever, when stuck).
            self.regs[USBCMD as usize / 2] |= CMD_HCRESET;
            return;
        }
        self.regs[USBCMD as usize / 2] = word;
        let status = &mut self.regs[USBSTS as usize / 2];
        if word & CMD_RUN != 0 {
            *status &= !STS_HCHALTED;
            self.state.halt_at = None;
        } else if *status & STS_HCHALTED == 0 && self.state.halt_at.is_none() {
            self.state.halt_at = Some(self.now_us.saturating_add(self.halt_delay_us));
        }
    }

    /// USBSTS as read now: HCHalted set once the halt is due.
    fn settle_status(&mut self) {
        if let Some(at) = self.state.halt_at {
            if self.now_us >= at {
                self.regs[USBSTS as usize / 2] |= STS_HCHALTED;
                self.state.halt_at = None;
            }
        }
    }
}

impl Io for Sim {
    fn out(&mut self, port: u16, byte: u8) {
        let index = self.index(port);
        let shift = (port & 1) * 8;
        self.regs[index] = (self.regs[index] & !(0xFF << shift)) | ((byte as u16) << shift);
    }

    fn read(&mut self, port: u16) -> u8 {
        (self.regs[self.index(port)] >> ((port & 1) * 8)) as u8
    }

    fn read_word(&mut self, port: u16) -> u16 {
        if let Some(root) = self.root_port(port) {
            return self.ports.read(root);
        }
        let index = self.index(port);
        // The controller clears the reset bit itself once the reset completes.
        if port == self.base + USBCMD && !self.stuck_reset {
            self.regs[0] &= !CMD_HCRESET;
        }
        if port == self.base + USBSTS {
            self.settle_status();
        }
        self.regs[index]
    }

    fn out_word(&mut self, port: u16, word: u16) {
        self.writes.push((port - self.base, word));
        let index = self.index(port);
        if let Some(root) = self.root_port(port) {
            self.ports.write(root, word, self.now_us);
        } else if port == self.base + USBCMD {
            self.write_command(word);
        } else if port == self.base + USBSTS {
            // Write-1-to-clear, but HCHalted is read-only.
            self.regs[index] &= !(word & !STS_HCHALTED);
        } else {
            self.regs[index] = word;
        }
    }

    fn read_dword(&mut self, port: u16) -> u32 {
        let index = self.index(port);
        u32::from(self.regs[index]) | (u32::from(self.regs[index + 1]) << 16)
    }

    fn out_dword(&mut self, port: u16, value: u32) {
        let index = self.index(port);
        self.writes.push((port - self.base, value as u16));
        self.writes
            .push((port - self.base + 2, (value >> 16) as u16));
        let value = if port == self.base + FRLISTBASE {
            self.state.frame_list_set = true;
            value & !0xFFF
        } else {
            value
        };
        self.regs[index] = value as u16;
        self.regs[index + 1] = (value >> 16) as u16;
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::delay::Delay;
    use super::*;

    const BASE: u16 = 0xC000;

    /// Once reset, the simulated controller walks no frame (FRNUM stands still) until it is
    /// configured and running; halting it stops the walk again.
    #[test]
    fn a_reset_controller_runs_the_schedule_only_configured_and_running() {
        let mut sim = Sim::new(BASE);
        assert!(
            sim.schedule_runs(),
            "nothing reset it: the firmware's running controller"
        );
        sim.out_word(BASE + USBCMD, CMD_HCRESET);
        assert_eq!(sim.read_word(BASE + USBCMD), 0, "HCRESET cleared itself");
        assert_eq!(sim.read_word(BASE + USBSTS), STS_HCHALTED);
        sim.run_frame();
        assert_eq!(sim.regs[FRNUM as usize / 2], 0, "halted: no frame");

        sim.out_word(BASE + USBCMD, CMD_RUN);
        assert!(!sim.schedule_runs(), "running over no frame list");
        sim.out_dword(BASE + FRLISTBASE, 0x0050_0000);
        assert!(sim.schedule_runs());
        assert_eq!(sim.read_word(BASE + USBSTS), 0, "running: HCHalted clear");
        sim.run_frame();
        assert_eq!(sim.regs[FRNUM as usize / 2], 1);

        sim.halt_delay_us = 500;
        sim.out_word(BASE + USBCMD, 0);
        assert!(!sim.schedule_runs());
        assert_eq!(sim.read_word(BASE + USBSTS), 0, "still finishing the frame");
        sim.delay_us(500);
        assert_eq!(sim.read_word(BASE + USBSTS), STS_HCHALTED);
        sim.out_word(BASE + USBSTS, STS_ALL);
        assert_eq!(sim.read_word(BASE + USBSTS), STS_HCHALTED, "read-only");
    }

    /// A full GRESET returns the registers to their defaults, the root ports included: a
    /// connected port comes back disabled with its connect change latched.
    #[test]
    fn a_full_global_reset_returns_the_defaults() {
        let mut sim = Sim::new(BASE);
        sim.plug_device(1, false);
        sim.regs[USBINTR as usize / 2] = INTR_ALL;
        sim.regs[SOFMOD as usize / 2] = 0x22;
        sim.out_word(BASE + portsc(1), port::PORTSC_CSC | port::PORTSC_PE);
        assert_ne!(sim.read_word(BASE + portsc(1)) & port::PORTSC_PE, 0);
        sim.out_word(BASE + USBCMD, CMD_GRESET);
        sim.delay_us(GRESET_HOLD_US);
        sim.out_word(BASE + USBCMD, 0);
        assert_eq!(sim.regs[USBINTR as usize / 2], 0);
        assert_eq!(sim.regs[SOFMOD as usize / 2], SOFMOD_DEFAULT);
        assert_eq!(sim.regs[USBSTS as usize / 2], STS_HCHALTED);
        let portsc1 = sim.read_word(BASE + portsc(1));
        assert_eq!(portsc1 & port::PORTSC_PE, 0, "disabled");
        assert_ne!(portsc1 & port::PORTSC_CSC, 0, "connect change latched");
        assert_eq!(sim.greset_holds, [(0, u64::from(GRESET_HOLD_US))]);
    }
}
