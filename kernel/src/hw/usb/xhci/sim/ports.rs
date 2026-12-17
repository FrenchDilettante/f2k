//! The simulated root-hub ports: each port's PORTSC with the semantics the controller applies —
//! connect and enable status, the change bits as write-1-to-clear, port power read/write, and a
//! port reset that completes synchronously on a connected port (enabled, reset-change latched)
//! and does nothing on an empty one.

use super::super::{
    PORTSC_CCS,
    PORTSC_CHANGE,
    PORTSC_CSC,
    PORTSC_PED,
    PORTSC_PIC_MASK,
    PORTSC_PLS_MASK,
    PORTSC_PP,
    PORTSC_PR,
    PORTSC_PRC,
    PORTSC_SPEED_MASK,
};

/// The port model: one PORTSC value and one plugged-device speed per port.
pub struct Ports {
    /// PORTSC per port, 0-based (port 1 at index 0).
    portsc: Vec<u32>,
    /// The plugged device's speed id per port (0: nothing plugged).
    plugged: Vec<u8>,
}

impl Ports {
    /// `count` ports, all empty and unpowered.
    pub fn new(count: u8) -> Self {
        Ports {
            portsc: vec![0; usize::from(count)],
            plugged: vec![0; usize::from(count)],
        }
    }

    /// How many ports there are.
    pub fn count(&self) -> u8 {
        self.portsc.len() as u8
    }

    /// Plug a device at the speed id `speed` into `port` (1-based). True when the port was
    /// empty. The connect status and its change bit latch.
    pub fn plug(&mut self, port: u8, speed: u8) -> bool {
        let index = usize::from(port - 1);
        let was_empty = self.plugged[index] == 0;
        self.plugged[index] = speed;
        let portsc = &mut self.portsc[index];
        *portsc |= PORTSC_CCS | PORTSC_CSC | (u32::from(speed) << 10);
        was_empty
    }

    /// Unplug `port`'s device. The connect status clears, its change bit latches.
    pub fn unplug(&mut self, port: u8) {
        let index = usize::from(port - 1);
        self.plugged[index] = 0;
        let portsc = &mut self.portsc[index];
        *portsc &= !(PORTSC_CCS | PORTSC_SPEED_MASK | PORTSC_PED);
        *portsc |= PORTSC_CSC;
    }

    /// The plugged device's speed id on `port` (0: nothing plugged).
    pub fn speed(&self, port: u8) -> u8 {
        self.plugged[usize::from(port - 1)]
    }

    /// PORTSC as read.
    pub fn read(&self, port: u8) -> u32 {
        self.portsc[usize::from(port - 1)]
    }

    /// A PORTSC write. Returns the change bits to report as a port status change event (0:
    /// none). A write carrying the reset bit resets the port and stores nothing else: on a
    /// connected port the reset completes synchronously — enabled, link state U0, reset change
    /// latched, reset bit reading clear — and on an empty port nothing at all happens. Otherwise
    /// the change bits written as ones clear, port power follows the write, and the enable bit
    /// (which writing cannot set or clear) is left alone.
    pub fn write(&mut self, port: u8, value: u32) -> u32 {
        let index = usize::from(port - 1);
        if value & PORTSC_PR != 0 {
            if self.plugged[index] == 0 {
                return 0;
            }
            let speed = self.plugged[index];
            let portsc = &mut self.portsc[index];
            *portsc &= !(PORTSC_PR | PORTSC_PLS_MASK | PORTSC_SPEED_MASK);
            *portsc |= PORTSC_PED | PORTSC_PRC | (u32::from(speed) << 10);
            return PORTSC_PRC;
        }
        let portsc = &mut self.portsc[index];
        *portsc &= !(value & PORTSC_CHANGE);
        *portsc &= !(PORTSC_PP | PORTSC_PIC_MASK);
        *portsc |= value & (PORTSC_PP | PORTSC_PIC_MASK);
        0
    }

    /// The controller reset's port state: connected ports keep their device and speed with the
    /// connect change latched, enabled and change bits otherwise cleared, power kept.
    pub fn controller_reset(&mut self) {
        for index in 0..self.portsc.len() {
            let plugged = self.plugged[index];
            let power = self.portsc[index] & (PORTSC_PP | PORTSC_PIC_MASK);
            self.portsc[index] = power
                | if plugged != 0 {
                    PORTSC_CCS | PORTSC_CSC | (u32::from(plugged) << 10)
                } else {
                    PORTSC_CSC
                };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{PLS_U0, SPEED_FULL, SPEED_LOW};
    use super::*;

    /// An empty port powers on, reads back powered, and resets to nothing.
    #[test]
    fn an_empty_port_powers_and_resets_to_nothing() {
        let mut ports = Ports::new(2);
        assert_eq!(ports.read(1), 0);
        assert_eq!(ports.write(1, PORTSC_PP), 0, "no event");
        assert_eq!(ports.read(1), PORTSC_PP);
        assert_eq!(
            ports.write(1, PORTSC_PP | PORTSC_PR),
            0,
            "no device, no reset"
        );
        assert_eq!(ports.read(1) & PORTSC_PR, 0, "the reset bit never latches");
        assert_eq!(ports.read(1) & PORTSC_PED, 0, "not enabled");
        assert_eq!(ports.read(1) & PORTSC_PRC, 0, "no reset change");
    }

    /// A plugged port latches the connect and its change bit, and a reset enables it
    /// synchronously with the reset change latched and the device's speed showing.
    #[test]
    fn a_plugged_port_resets_to_enabled() {
        let mut ports = Ports::new(2);
        assert!(ports.plug(1, SPEED_FULL));
        let portsc = ports.read(1);
        assert_ne!(portsc & PORTSC_CCS, 0);
        assert_ne!(portsc & PORTSC_CSC, 0);
        assert_eq!((portsc & PORTSC_SPEED_MASK) >> 10, u32::from(SPEED_FULL));

        assert_eq!(ports.write(1, PORTSC_PP), 0);
        assert_eq!(
            ports.write(1, PORTSC_PP | PORTSC_PR),
            PORTSC_PRC,
            "the reset event"
        );
        let portsc = ports.read(1);
        assert_ne!(portsc & PORTSC_PED, 0, "enabled by the reset");
        assert_ne!(portsc & PORTSC_PRC, 0, "reset change latched");
        assert_eq!(portsc & PORTSC_PR, 0, "the reset bit reads clear");
        assert_eq!((portsc & PORTSC_PLS_MASK) >> 5, PLS_U0);
        assert_eq!((portsc & PORTSC_SPEED_MASK) >> 10, u32::from(SPEED_FULL));
        assert_ne!(portsc & PORTSC_PP, 0, "power kept");

        // The change bits clear when written as ones; power follows the write.
        assert_eq!(ports.write(1, PORTSC_PRC | PORTSC_CSC), 0);
        assert_eq!(ports.read(1) & (PORTSC_PRC | PORTSC_CSC), 0);
        assert_eq!(ports.write(1, 0), 0);
        assert_eq!(ports.read(1) & PORTSC_PP, 0, "power off");
        assert_ne!(
            ports.read(1) & PORTSC_PED,
            0,
            "the enable bit is not writable"
        );
    }

    /// Unplugging clears the connect status and latches the change; the controller reset keeps
    /// plugged devices with their change latched.
    #[test]
    fn unplug_and_controller_reset() {
        let mut ports = Ports::new(2);
        ports.plug(1, SPEED_LOW);
        ports.plug(2, SPEED_FULL);
        ports.write(1, PORTSC_PP | PORTSC_PR);
        ports.unplug(1);
        let portsc = ports.read(1);
        assert_eq!(portsc & PORTSC_CCS, 0);
        assert_ne!(portsc & PORTSC_CSC, 0);
        assert_eq!(ports.speed(1), 0);

        ports.controller_reset();
        let portsc = ports.read(2);
        assert_ne!(portsc & PORTSC_CCS, 0, "still connected");
        assert_ne!(portsc & PORTSC_CSC, 0, "connect change latched");
        assert_eq!(portsc & PORTSC_PED, 0, "not enabled after the reset");
        assert_eq!((portsc & PORTSC_SPEED_MASK) >> 10, u32::from(SPEED_FULL));
        assert_eq!(
            ports.read(1) & PORTSC_CCS,
            0,
            "the unplugged port stays empty"
        );
    }
}
