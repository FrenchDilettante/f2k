//! The simulated register file: sixteen 16-bit registers at `base` (the I/O BAR4 block), reached
//! through [`Io`], with every word/dword write logged in [`Sim::writes`]. The controller's own
//! reset model lives here: it clears USBCMD's HCRESET bit itself on the next read (unless
//! [`Sim::stuck_reset`] holds it), and USBSTS is write-1-to-clear. The root ports' PORTSC
//! registers are the port model's ([`super::port`]): their reads and writes go there.

use super::super::*;
use super::Sim;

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
        self.regs[index]
    }

    fn out_word(&mut self, port: u16, word: u16) {
        self.writes.push((port - self.base, word));
        let index = self.index(port);
        if let Some(root) = self.root_port(port) {
            self.ports.write(root, word, self.now_us);
        } else if port == self.base + USBSTS {
            // The status register is write-1-to-clear as a whole.
            self.regs[index] &= !word;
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
        self.regs[index] = value as u16;
        self.regs[index + 1] = (value >> 16) as u16;
    }
}
