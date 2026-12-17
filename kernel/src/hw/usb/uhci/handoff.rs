//! The UHCI function's PCI side: taking the controller over from the firmware before the reset,
//! and routing its interrupt to the PCI pin once a handler is connected.
//!
//! A BIOS with USB legacy keyboard/mouse support runs the controller itself and leaves its legacy
//! support register (LEGSUP, the configuration word at 0xC0 of the Intel PIIX/ICH UHCI functions
//! that every UHCI controller copies) with SMI-on-USB-IRQ and the port 60h/64h traps enabled, so
//! the controller's interrupts and the keyboard controller's ports go to System Management Mode
//! instead of the operating system. LEGSUP:
//!
//! - bit 15: the end-of-A20GATE pass-through sequence status (write 1 to clear);
//! - bit 13: USBPIRQDEN, the controller's interrupt routed to its PCI interrupt pin;
//! - bit 12: the USB interrupt status (read-only);
//! - bits 11:8: the trap status bits (write 1 to clear);
//! - bits 7:0: the SMI and trap enables.
//!
//! The take-over ([`take_over`]) follows Linux's `uhci_reset_hc` (drivers/usb/host/pci-quirks.c):
//! LEGSUP written 0x8F00 — the four trap status bits and the pass-through status cleared, every
//! SMI and trap enable off, PIRQDEN off until a handler is connected — and the command register's
//! I/O decoding (the register block is the I/O BAR4) and bus mastering (the controller fetches the
//! frame list and the TDs by DMA) enabled. The status half of the command dword is
//! write-one-to-clear, so the command goes out through [`write_command`], which leaves it alone.
//! After the controller is set up and its interrupt object connected, [`route_interrupt`] writes
//! 0x2000 (PIRQDEN alone), Linux's `USBLEGSUP_DEFAULT`: without it the controller raises no PCI
//! interrupt at all.
//!
//! Both are pure over the [`ConfigIo`] seam, so the host tests run them against the PCI testkit's
//! simulated configuration space; on target the probe passes configuration mechanism #1's ports.

use crate::hw::pci::config::{
    read_command,
    read_config_bytes,
    write_command,
    write_config_bytes,
    ConfigIo,
    Function,
    COMMAND_IO_SPACE,
};

/// LEGSUP, the legacy support register: the configuration word at 0xC0.
pub const LEGSUP: u8 = 0xC0;
/// LEGSUP bit 13: USBPIRQDEN, the controller's interrupt routed to its PCI interrupt pin.
pub const LEGSUP_PIRQDEN: u16 = 1 << 13;
/// LEGSUP's write-one-to-clear status bits (15 and 11:8): written as ones with every enable as
/// zero, the take-over's value, 0x8F00.
pub const LEGSUP_RWC: u16 = 0x8F00;
/// The command register's bit 2: Bus Master, the function may initiate memory cycles (DMA).
pub const COMMAND_BUS_MASTER: u32 = 1 << 2;

/// What the take-over found and left, for the report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handoff {
    /// LEGSUP as the firmware left it.
    pub legsup: u16,
    /// The command register as the firmware left it.
    pub command: u16,
    /// The command register as the take-over left it (I/O decoding and bus mastering on).
    pub enabled: u16,
}

/// LEGSUP's word.
fn read_legsup<C: ConfigIo>(cfg: &mut C, function: Function) -> u16 {
    let mut bytes = [0u8; 2];
    read_config_bytes(
        cfg,
        function.bus,
        function.dev,
        function.func,
        LEGSUP,
        &mut bytes,
    );
    u16::from_le_bytes(bytes)
}

/// Write LEGSUP's word (the dword's other half, reserved, is written back as read).
fn write_legsup<C: ConfigIo>(cfg: &mut C, function: Function, value: u16) {
    write_config_bytes(
        cfg,
        function.bus,
        function.dev,
        function.func,
        LEGSUP,
        &value.to_le_bytes(),
    );
}

/// Take the controller over from the firmware, before its reset: LEGSUP's SMIs and traps off and
/// its status cleared (0x8F00), then I/O decoding and bus mastering enabled in the command
/// register, the status bits left alone.
pub fn take_over<C: ConfigIo>(cfg: &mut C, function: Function) -> Handoff {
    let legsup = read_legsup(cfg, function);
    write_legsup(cfg, function, LEGSUP_RWC);
    let command = read_command(cfg, function);
    let enabled = command | COMMAND_IO_SPACE | COMMAND_BUS_MASTER;
    if enabled != command {
        write_command(cfg, function, enabled);
    }
    Handoff {
        legsup,
        command: command as u16,
        enabled: enabled as u16,
    }
}

/// Route the controller's interrupt to its PCI pin (LEGSUP = PIRQDEN alone), once the controller
/// is set up and a handler is connected for the pin.
pub fn route_interrupt<C: ConfigIo>(cfg: &mut C, function: Function) {
    write_legsup(cfg, function, LEGSUP_PIRQDEN);
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::hw::pci::config::COMMAND_STATUS;
    use crate::hw::pci::testkit::{program_device, SimConfig};

    const UHCI: Function = Function::new(0, 1, 2);

    /// A PIIX-like UHCI function as a legacy-USB BIOS leaves it: LEGSUP with the 60h/64h traps
    /// and SMI-on-IRQ enabled and a trap status latched, I/O decoding on, bus mastering off, and
    /// latched status bits in the status register.
    fn firmware_left() -> SimConfig {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 1, 2, 0x8086, 0x7020, 0x01, 0x0C_03_00, 0x00);
        // LEGSUP 0x0D3F: a trap status (bit 8), PIRQDEN off, the enables on; the reserved upper
        // half 0x1234.
        sim.set(0, 1, 2, LEGSUP, 0x1234_013F | 0x0C00);
        // Status: Received Master Abort (bit 13) and Detected Parity Error (bit 15) latched.
        sim.set(0, 1, 2, COMMAND_STATUS, 0xA280_0001);
        sim
    }

    /// The take-over writes 0x8F00 to LEGSUP (the reserved half untouched) before anything else,
    /// and sets bus mastering with I/O decoding kept on, through a command write that carries
    /// zero in the status half: the latched status bits survive.
    #[test]
    fn the_take_over_clears_legsup_and_enables_bus_mastering_without_touching_status() {
        let mut sim = firmware_left();
        let handoff = take_over(&mut sim, UHCI);
        assert_eq!(
            handoff,
            Handoff {
                legsup: 0x0D3F,
                command: 0x0001,
                enabled: 0x0005,
            }
        );
        assert_eq!(
            sim.raw(0, 1, 2, LEGSUP),
            0x1234_8F00,
            "0x8F00, upper half kept"
        );
        let command_status = sim.raw(0, 1, 2, COMMAND_STATUS);
        assert_eq!(command_status & 0xFFFF, 0x0005, "I/O space and bus master");
        assert_eq!(command_status >> 16, 0xA280, "no status bit was cleared");

        // The writes: LEGSUP first, then the command, whose status half went out as zero.
        let writes: Vec<_> = sim
            .writes
            .iter()
            .map(|&(at, value)| (at.offset, value))
            .collect();
        assert_eq!(
            writes,
            [(LEGSUP, 0x1234_8F00), (COMMAND_STATUS, 0x0000_0005)]
        );
    }

    /// A function with decoding off gets I/O decoding too; one already set up gets no command
    /// write at all.
    #[test]
    fn the_take_over_enables_io_decoding_and_writes_the_command_only_when_needed() {
        let mut sim = firmware_left();
        sim.set(0, 1, 2, COMMAND_STATUS, 0x0280_0000);
        assert_eq!(take_over(&mut sim, UHCI).enabled, 0x0005);
        assert_eq!(sim.raw(0, 1, 2, COMMAND_STATUS), 0x0280_0005);

        let mut sim = firmware_left();
        sim.set(0, 1, 2, COMMAND_STATUS, 0x0280_0007);
        take_over(&mut sim, UHCI);
        assert!(
            !sim.writes
                .iter()
                .any(|&(at, _)| at.offset == COMMAND_STATUS),
            "nothing to enable, no command write"
        );
    }

    /// The take-over, the reset and then the routing: LEGSUP goes 0x8F00 before and 0x2000 after,
    /// in that order and nothing else in between.
    #[test]
    fn pirqden_is_written_after_the_take_over() {
        let mut sim = firmware_left();
        take_over(&mut sim, UHCI);
        route_interrupt(&mut sim, UHCI);
        let legsup: Vec<u32> = sim
            .writes
            .iter()
            .filter(|&&(at, _)| at.offset == LEGSUP)
            .map(|&(_, value)| value & 0xFFFF)
            .collect();
        assert_eq!(legsup, [0x8F00, 0x2000]);
        assert_eq!(sim.raw(0, 1, 2, LEGSUP) & 0xFFFF, u32::from(LEGSUP_PIRQDEN));
    }
}
