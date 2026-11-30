//! Configuration space: the register offsets, the [`ConfigIo`] seam addressed by
//! [`ConfigAddress`], configuration mechanism #1's port pair, and byte-granular access built on
//! the seam's dword accesses.

use crate::hal::Io;
use crate::sync::spin::SpinLock;

// Configuration-space register offsets (dword-aligned unless noted).
/// Vendor ID (0x00) and device ID (0x02) share the first dword.
pub const VENDOR_DEVICE: u8 = 0x00;
/// The command register (0x04) and the status register (0x06) share the second dword.
pub const COMMAND_STATUS: u8 = 0x04;
/// Revision ID (0x08), then the 24-bit class code (prog IF, subclass, base class) at 0x09-0x0B.
pub const REVISION_CLASS: u8 = 0x08;
/// Header type at 0x0E, inside the dword at 0x0C.
pub const HEADER_TYPE: u8 = 0x0C;
/// BAR0; BARs run 0x10-0x27, six slots.
pub const BAR: u8 = 0x10;
/// The last BAR slot's offset (0x27 is the high byte of BAR5).
pub const BAR_END: u8 = 0x28;
/// The bridge header's bus-number registers: primary 0x18, secondary 0x19, subordinate 0x1A.
pub const BRIDGE_BUS_NUMBERS: u8 = 0x18;
/// The capabilities pointer of the type-0 and type-1 layouts (0x34; a CardBus header's is 0x14).
pub const CAPABILITIES_POINTER: u8 = 0x34;
/// The CardBus layout's capabilities pointer.
pub const CARDBUS_CAPABILITIES_POINTER: u8 = 0x14;
/// Interrupt line (0x3C) and pin (0x3D) share the dword at 0x3C; a bridge's bridge-control
/// register is the dword's upper half (0x3E).
pub const INTERRUPT_LINE: u8 = 0x3C;
/// The ISA bridge's PIRQ route-control registers, 0x60-0x63.
pub const PIRQ_ROUTE_CONTROL: u8 = 0x60;

/// The vendor ID an empty slot reads.
pub const INVALID_VENDOR: u16 = 0xFFFF;

// Header type: bit 7 marks a multifunction device; the low bits give the layout (0 = general
// device with six BARs, 1 = PCI-to-PCI bridge with two BARs, 2 = CardBus).
pub(super) const HEADER_TYPE_MULTIFUNCTION: u32 = 0x80 << 16;
pub(super) const HEADER_LAYOUT_MASK: u8 = 0x7F;

// The command register: I/O-space and memory-space decoding (bits 0 and 1), and bit 10, which
// turns the function's INTx line off. The status register's bit 4 says a capability list is there.
// The status bits are write-one-to-clear, so a write of the command/status dword carries zero in
// the upper half: it leaves every status bit as it was.
pub const COMMAND_IO_SPACE: u32 = 1 << 0;
pub const COMMAND_MEMORY_SPACE: u32 = 1 << 1;
pub const COMMAND_INTX_DISABLE: u32 = 1 << 10;
pub const STATUS_CAPABILITIES_LIST: u32 = 1 << (16 + 4);

/// One function's address: bus, device (slot) and function, without a register offset.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Function {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
}

impl Function {
    pub const fn new(bus: u8, dev: u8, func: u8) -> Self {
        Self { bus, dev, func }
    }

    /// The address of the function's register at `offset`.
    pub const fn reg(self, offset: u8) -> ConfigAddress {
        ConfigAddress::new(self.bus, self.dev, self.func, offset)
    }
}

/// The function's command register (the low half of [`COMMAND_STATUS`]).
pub fn read_command<C: ConfigIo>(cfg: &mut C, function: Function) -> u32 {
    cfg.read_config(function.reg(COMMAND_STATUS)) & 0xFFFF
}

/// Write the function's command register, leaving the status register's write-one-to-clear bits
/// alone.
pub fn write_command<C: ConfigIo>(cfg: &mut C, function: Function, command: u32) {
    cfg.write_config(function.reg(COMMAND_STATUS), command & 0xFFFF);
}

/// A PCI configuration-space register address: bus, device (slot), function, and the
/// register offset within the function's 256-byte space.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ConfigAddress {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub offset: u8,
}

impl ConfigAddress {
    pub const fn new(bus: u8, dev: u8, func: u8, offset: u8) -> Self {
        Self {
            bus,
            dev,
            func,
            offset,
        }
    }

    /// The configuration-mechanism-#1 address dword for this register: bit 31 set to enable
    /// the cycle, bus in bits 23-16, device in 15-11, function in 10-8, the dword-aligned
    /// register number in 7-2.
    pub const fn dword(&self) -> u32 {
        0x8000_0000
            | (self.bus as u32) << 16
            | (self.dev as u32) << 11
            | (self.func as u32) << 8
            | (self.offset as u32) & 0xFC
    }
}

/// The configuration-space access seam: dword reads and writes of one function's registers.
pub trait ConfigIo {
    /// Read one dword-aligned register.
    fn read_config(&mut self, addr: ConfigAddress) -> u32;
    /// Write one dword-aligned register.
    fn write_config(&mut self, addr: ConfigAddress, value: u32);
}

/// The configuration mechanism's address port: the address dword goes here.
pub const CONFIG_ADDRESS_PORT: u16 = 0xCF8;
/// The configuration mechanism's data port: the selected register's dword reads/writes here.
pub const CONFIG_DATA_PORT: u16 = 0xCFC;

/// Configuration mechanism #1's lock (Windows 2000's HAL keeps one, HalpPCIConfigLock): an
/// access is two, the address then the data, and an access on another processor (or, on this one,
/// after a preemption: HalGetBusData comes at any level) between them would read or write the
/// other's register. Taken with interrupts masked over the pair; a leaf lock.
static CONFIG_LOCK: SpinLock = SpinLock::new();

/// Configuration mechanism #1's address/data port pair, reached through [`Io`] like every
/// device's registers; each access holds [`CONFIG_LOCK`].
pub struct PortsConfig<IoT: Io> {
    io: IoT,
}

impl<IoT: Io> PortsConfig<IoT> {
    pub const fn new(io: IoT) -> Self {
        PortsConfig { io }
    }
}

impl<IoT: Io> ConfigIo for PortsConfig<IoT> {
    fn read_config(&mut self, addr: ConfigAddress) -> u32 {
        let _lock = CONFIG_LOCK.acquire_masked();
        self.io.out_dword(CONFIG_ADDRESS_PORT, addr.dword());
        self.io.read_dword(CONFIG_DATA_PORT)
    }

    fn write_config(&mut self, addr: ConfigAddress, value: u32) {
        let _lock = CONFIG_LOCK.acquire_masked();
        self.io.out_dword(CONFIG_ADDRESS_PORT, addr.dword());
        self.io.out_dword(CONFIG_DATA_PORT, value);
    }
}

/// Read up to `buffer.len()` bytes of a function's configuration space starting at byte
/// `offset`, through dword config accesses (an unaligned start or tail is assembled from the
/// covering dwords). Returns the bytes read: the buffer's length capped at the 256-byte space
/// past `offset`.
pub fn read_config_bytes<C: ConfigIo>(
    cfg: &mut C,
    bus: u8,
    dev: u8,
    func: u8,
    offset: u8,
    buffer: &mut [u8],
) -> usize {
    let start = offset as usize;
    let count = buffer.len().min(256 - start);
    let mut done = 0;
    while done < count {
        let at = (start + done) & !3;
        let dword = cfg.read_config(ConfigAddress::new(bus, dev, func, at as u8));
        let bytes = dword.to_le_bytes();
        let skip = (start + done) - at;
        let take = (count - done).min(4 - skip);
        buffer[done..done + take].copy_from_slice(&bytes[skip..skip + take]);
        done += take;
    }
    count
}

/// Write `buffer` into a function's configuration space starting at byte `offset`,
/// read-modify-write per touched dword so the bytes beside the written range keep their values.
/// Returns the bytes written, capped like [`read_config_bytes`].
pub fn write_config_bytes<C: ConfigIo>(
    cfg: &mut C,
    bus: u8,
    dev: u8,
    func: u8,
    offset: u8,
    buffer: &[u8],
) -> usize {
    let start = offset as usize;
    let count = buffer.len().min(256 - start);
    let mut done = 0;
    while done < count {
        let at = (start + done) & !3;
        let addr = ConfigAddress::new(bus, dev, func, at as u8);
        let mut dword = cfg.read_config(addr);
        let mut bytes = dword.to_le_bytes();
        let skip = (start + done) - at;
        let take = (count - done).min(4 - skip);
        bytes[skip..skip + take].copy_from_slice(&buffer[done..done + take]);
        dword = u32::from_le_bytes(bytes);
        cfg.write_config(addr, dword);
        done += take;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::pci::testkit::*;

    #[test]
    fn config_address_dword_encodes_mechanism_one() {
        assert_eq!(ConfigAddress::new(0, 0, 0, 0x00).dword(), 0x8000_0000);
        assert_eq!(ConfigAddress::new(0, 1, 0, 0x08).dword(), 0x8000_0808);
        assert_eq!(ConfigAddress::new(0, 7, 0, 0x60).dword(), 0x8000_3860);
        assert_eq!(ConfigAddress::new(2, 31, 7, 0xFF).dword(), 0x8002_FFFC);
    }

    /// A simulated port space holding the mechanism's address/data port pair: the address
    /// dword latches at 0xCF8, and 0xCFC reads/writes the addressed register of a two-function
    /// config space.
    struct PortSim {
        address: u32,
        space: [[u32; 64]; 2],
    }

    impl PortSim {
        fn new() -> Self {
            PortSim {
                address: 0,
                space: [[0; 64]; 2],
            }
        }

        /// The function the latched address selects, if the cycle is enabled and the function
        /// is one of the two this space models; None is the empty slot (all ones).
        fn selected(&self) -> Option<usize> {
            if self.address & 0x8000_0000 == 0 {
                return None;
            }
            let func = ((self.address >> 8) & 0x7) as usize;
            (func < 2).then_some(func)
        }
    }

    impl Io for PortSim {
        fn out(&mut self, port: u16, byte: u8) {
            let _ = (port, byte);
            unimplemented!("this port space takes no byte writes");
        }

        fn read(&mut self, port: u16) -> u8 {
            let _ = port;
            unimplemented!("this port space takes no byte reads");
        }

        fn read_word(&mut self, port: u16) -> u16 {
            let _ = port;
            unimplemented!("this port space takes no word reads");
        }

        fn read_dword(&mut self, port: u16) -> u32 {
            match port {
                CONFIG_DATA_PORT => match self.selected() {
                    Some(func) => {
                        let offset = (self.address & 0xFC) as usize / 4;
                        self.space[func][offset]
                    }
                    None => 0xFFFF_FFFF,
                },
                _ => unimplemented!("no such port"),
            }
        }

        fn out_dword(&mut self, port: u16, value: u32) {
            match port {
                CONFIG_ADDRESS_PORT => self.address = value,
                CONFIG_DATA_PORT => {
                    if let Some(func) = self.selected() {
                        let offset = (self.address & 0xFC) as usize / 4;
                        self.space[func][offset] = value;
                    }
                }
                _ => unimplemented!("no such port"),
            }
        }
    }

    /// The port adapter selects the register with the address dword and moves the data dword
    /// through 0xCFC, in both directions.
    #[test]
    fn the_port_adapter_moves_config_dwords_through_0xcf8_and_0xcfc() {
        let mut sim = PortSim::new();
        sim.space[1][0] = 0x1234_5678; // function 1's vendor/device dword
        let mut cfg = PortsConfig::new(&mut sim);
        // The read goes to function 1 (func bits 10-8): 0x8000_0000 | 1 << 8 | 0x00.
        assert_eq!(
            cfg.read_config(ConfigAddress::new(0, 0, 1, VENDOR_DEVICE)),
            0x1234_5678
        );
        cfg.write_config(ConfigAddress::new(0, 0, 1, INTERRUPT_LINE), 0x0000_0B00);
        assert_eq!(sim.space[1][0x3C / 4], 0x0000_0B00);
        // A disabled cycle (bit 31 clear) must not be generated: the address dword always has
        // it set.
        assert_eq!(sim.address & 0x8000_0000, 0x8000_0000);
    }

    /// Byte-granular config reads assemble across dword boundaries: an unaligned start and tail
    /// come from the covering dwords, and the read caps at the 256-byte space.
    #[test]
    fn config_bytes_read_across_dword_boundaries() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 4, 0, 0x8086, 0x100E, 0x03, 0x020000, 0x00);
        sim.set(0, 4, 0, INTERRUPT_LINE, (0x03u32 << 8) | 0x0B); // pin 3, line 11
        sim.set(0, 4, 0, 0x40, 0xDEAD_BEEF);

        // From 0x3C, eight bytes: the interrupt dword whole, then the low half of 0x40.
        let mut buffer = [0u8; 8];
        let read = read_config_bytes(&mut sim, 0, 4, 0, 0x3C, &mut buffer);
        assert_eq!(read, 8);
        assert_eq!(
            buffer,
            [0x0B, 0x03, 0x00, 0x00, 0xEF, 0xBE, 0xAD, 0xDE],
            "little-endian bytes from the two covering dwords"
        );

        // An unaligned start: from 0x3D, four bytes span the 0x3C and 0x40 dwords.
        let mut four = [0u8; 4];
        let read = read_config_bytes(&mut sim, 0, 4, 0, 0x3D, &mut four);
        assert_eq!(read, 4);
        assert_eq!(four, [0x03, 0x00, 0x00, 0xEF]);

        // Past the space's end the read stops at 256.
        let mut tail = [0u8; 8];
        let read = read_config_bytes(&mut sim, 0, 4, 0, 0xFE, &mut tail);
        assert_eq!(read, 2);
    }

    /// Byte-granular config writes are read-modify-write per touched dword: the bytes beside the
    /// written range keep their values.
    #[test]
    fn config_bytes_write_preserves_the_neighbouring_bytes() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 4, 0, 0x8086, 0x100E, 0x03, 0x020000, 0x00);
        sim.set(0, 4, 0, INTERRUPT_LINE, 0x0000_0B03);

        // Write four bytes at 0x3E: the top half of the 0x3C dword and the low half of 0x40.
        let written = write_config_bytes(&mut sim, 0, 4, 0, 0x3E, &[0xA5, 0x5A, 0x11, 0x22]);
        assert_eq!(written, 4);
        assert_eq!(
            sim.raw(0, 4, 0, INTERRUPT_LINE),
            0x5AA5_0B03,
            "the low half of the 0x3C dword is untouched"
        );
        assert_eq!(sim.raw(0, 4, 0, 0x40), 0x0000_2211);
    }
}
