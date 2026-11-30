//! The bus walk and the device table it fills.

use super::bar::{read_bars, Bar};
use super::config::{
    ConfigAddress,
    ConfigIo,
    Function,
    BRIDGE_BUS_NUMBERS,
    HEADER_TYPE,
    HEADER_TYPE_MULTIFUNCTION,
    INTERRUPT_LINE,
    INVALID_VENDOR,
    REVISION_CLASS,
    VENDOR_DEVICE,
};

/// Devices per bus and functions per device.
pub const MAX_DEVICES_PER_BUS: u8 = 32;
pub const MAX_FUNCTIONS: u8 = 8;

/// The scan table's capacity: a fixed array plus a count, since this layer runs before any
/// allocator exists.
pub const MAX_DEVICES: usize = 256;

/// One enumerated function.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Device {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor: u16,
    pub device: u16,
    pub revision: u8,
    /// The 24-bit class code: base class, subclass, prog IF.
    pub class_code: u32,
    pub header_type: u8,
    pub bars: [Bar; 6],
    pub interrupt_pin: u8,
    pub interrupt_line: u8,
}

impl Device {
    /// The function's configuration-space address.
    pub const fn function(&self) -> Function {
        Function::new(self.bus, self.dev, self.func)
    }

    /// The base class code.
    pub fn class(&self) -> u8 {
        (self.class_code >> 16) as u8
    }

    /// The subclass code.
    pub fn subclass(&self) -> u8 {
        (self.class_code >> 8) as u8
    }

    /// Whether header-type bit 7 marks the device multifunction.
    pub fn is_multifunction(&self) -> bool {
        self.header_type & 0x80 != 0
    }

    /// Whether this is a PCI-to-PCI bridge (class 0x06, subclass 0x04).
    pub fn is_pci_bridge(&self) -> bool {
        self.class() == 0x06 && self.subclass() == 0x04
    }

    /// Whether this is the ISA bridge (class 0x06, subclass 0x01) carrying the PIRQ
    /// route-control registers.
    pub fn is_isa_bridge(&self) -> bool {
        self.class() == 0x06 && self.subclass() == 0x01
    }
}

const EMPTY_DEVICE: Device = Device {
    bus: 0,
    dev: 0,
    func: 0,
    vendor: INVALID_VENDOR,
    device: 0,
    revision: 0,
    class_code: 0,
    header_type: 0,
    bars: [Bar::None; 6],
    interrupt_pin: 0,
    interrupt_line: 0,
};

/// The devices a scan found, in a fixed-capacity table (no allocator at this layer): the
/// array plus the count of entries in use.
pub struct Devices {
    devices: [Device; MAX_DEVICES],
    count: usize,
}

impl Devices {
    pub const fn new() -> Self {
        Devices {
            devices: [EMPTY_DEVICE; MAX_DEVICES],
            count: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The devices found, in enumeration order.
    pub fn as_slice(&self) -> &[Device] {
        &self.devices[..self.count]
    }

    pub fn iter(&self) -> impl Iterator<Item = &Device> {
        self.as_slice().iter()
    }

    /// The device at an exact bus/device/function address, if the scan found one.
    pub fn find(&self, bus: u8, dev: u8, func: u8) -> Option<&Device> {
        self.as_slice()
            .iter()
            .find(|d| d.bus == bus && d.dev == dev && d.func == func)
    }

    pub(super) fn has_room(&self) -> bool {
        self.count < MAX_DEVICES
    }

    pub(super) fn push(&mut self, device: Device) {
        if self.has_room() {
            self.devices[self.count] = device;
            self.count += 1;
        }
    }
}

impl Default for Devices {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> IntoIterator for &'a Devices {
    type IntoIter = core::slice::Iter<'a, Device>;
    type Item = &'a Device;

    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

/// Scan every reachable PCI function from bus 0 (the walk the module comment describes).
pub fn scan<C: ConfigIo>(cfg: &mut C) -> Devices {
    let mut devices = Devices::new();
    scan_into(cfg, &mut devices);
    devices
}

/// Scan into an existing table. The boot scans into its static table directly: a 40 KiB
/// [`Devices`] as a stack local would overflow the boot stack into the bss beside it.
pub fn scan_into<C: ConfigIo>(cfg: &mut C, devices: &mut Devices) {
    let mut visited = [false; 256];
    visited[0] = true;
    scan_bus(cfg, 0, devices, &mut visited);
}

fn scan_bus<C: ConfigIo>(cfg: &mut C, bus: u8, devices: &mut Devices, visited: &mut [bool; 256]) {
    for dev in 0..MAX_DEVICES_PER_BUS {
        if read_vendor(cfg, bus, dev, 0) == INVALID_VENDOR {
            continue;
        }
        let header = cfg.read_config(ConfigAddress::new(bus, dev, 0, HEADER_TYPE));
        let functions = if header & HEADER_TYPE_MULTIFUNCTION != 0 {
            0..MAX_FUNCTIONS
        } else {
            0..1
        };
        for func in functions {
            if func != 0 && read_vendor(cfg, bus, dev, func) == INVALID_VENDOR {
                continue;
            }
            let device = read_device(cfg, bus, dev, func);
            let secondary = if device.is_pci_bridge() {
                let buses = cfg.read_config(ConfigAddress::new(bus, dev, func, BRIDGE_BUS_NUMBERS));
                Some((buses >> 8) as u8) // the secondary-bus register is offset 0x19
            } else {
                None
            };
            devices.push(device);
            if let Some(secondary) = secondary {
                let known = visited[secondary as usize];
                if secondary != 0 && !known && devices.has_room() {
                    visited[secondary as usize] = true;
                    scan_bus(cfg, secondary, devices, visited);
                }
            }
        }
    }
}

fn read_vendor<C: ConfigIo>(cfg: &mut C, bus: u8, dev: u8, func: u8) -> u16 {
    cfg.read_config(ConfigAddress::new(bus, dev, func, VENDOR_DEVICE)) as u16
}

/// Read one function's common header and size its BARs into a device record.
fn read_device<C: ConfigIo>(cfg: &mut C, bus: u8, dev: u8, func: u8) -> Device {
    let addr = |offset: u8| ConfigAddress::new(bus, dev, func, offset);
    let vendor_device = cfg.read_config(addr(VENDOR_DEVICE));
    let revision_class = cfg.read_config(addr(REVISION_CLASS));
    let header = cfg.read_config(addr(HEADER_TYPE));
    let header_type = (header >> 16) as u8;

    let class_code = (revision_class >> 8) & 0x00FF_FFFF;
    let bars = read_bars(cfg, Function::new(bus, dev, func), header_type, class_code);

    let interrupts = cfg.read_config(addr(INTERRUPT_LINE));
    Device {
        bus,
        dev,
        func,
        vendor: vendor_device as u16,
        device: (vendor_device >> 16) as u16,
        revision: revision_class as u8,
        class_code,
        header_type,
        bars,
        interrupt_line: interrupts as u8,
        interrupt_pin: (interrupts >> 8) as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::pci::config::PIRQ_ROUTE_CONTROL;
    use crate::hw::pci::routing::{route, PirqRoutes};
    use crate::hw::pci::testkit::*;

    /// An empty slot reads vendor 0xFFFF and is skipped; only the programmed functions
    /// appear, and a bus with nothing on it scans to nothing.
    #[test]
    fn empty_slots_are_skipped() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 3, 0, 0x8086, 0x1237, 0x02, 0x060100, 0x00);
        let devices = scan(&mut sim);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices.find(0, 3, 0).unwrap().vendor, 0x8086);
        assert!(devices.find(0, 0, 0).is_none());
        assert!(devices.find(0, 3, 1).is_none());

        let empty = scan(&mut SimConfig::new());
        assert!(empty.is_empty());
        assert_eq!(empty.len(), 0);
        assert_eq!(empty.iter().count(), 0);
    }

    /// Header-type bit 7 marks a multifunction device: all eight functions are probed and
    /// the empty ones skipped; without it only function 0 is.
    #[test]
    fn multifunction_devices_enumerate_all_functions() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 5, 0, 0x8086, 0x7010, 0x00, 0x060100, 0x80);
        program_device(&mut sim, 0, 5, 2, 0x8086, 0x7011, 0x00, 0x020000, 0x80);
        let devices = scan(&mut sim);
        assert_eq!(devices.len(), 2);
        assert!(devices.find(0, 5, 0).is_some());
        assert!(devices.find(0, 5, 1).is_none());
        assert_eq!(devices.find(0, 5, 2).unwrap().device, 0x7011);

        // Single-function: a stray function 1 is not probed.
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 6, 0, 0x8086, 0x1237, 0x00, 0x060100, 0x00);
        program_device(&mut sim, 0, 6, 1, 0x8086, 0x9999, 0x00, 0x060100, 0x00);
        let devices = scan(&mut sim);
        assert_eq!(devices.len(), 1);
        assert!(devices.find(0, 6, 1).is_none());
    }

    /// A PCI-to-PCI bridge (class 0x06, subclass 0x04) is recursed into through its
    /// secondary-bus register (offset 0x19), so the devices on the secondary bus are
    /// enumerated under their own bus number. A bridge looping back to an already-visited
    /// bus is not walked again, and the bridge's own BAR probing stops at its two BAR
    /// slots — the bus-number registers are never written.
    #[test]
    fn bridge_recursion_enumerates_the_secondary_bus() {
        let mut sim = SimConfig::new();
        // Bus 0, device 1: the bridge, secondary bus 2.
        program_device(&mut sim, 0, 1, 0, 0x8086, 0x7010, 0x00, 0x060400, 0x01);
        sim.set(0, 1, 0, BRIDGE_BUS_NUMBERS, 0x0002_0200); // primary 0, secondary 2
                                                           // Bus 2, device 0: a VGA card with one
                                                           // memory BAR.
        program_device(&mut sim, 2, 0, 0, 0x1234, 0x5678, 0x02, 0x030000, 0x00);
        set_bar(&mut sim, 2, 0, 0, 0, 0xE200_0000, 0xFFFF_F000);
        // Bus 2, device 1: a bridge pointing back at bus 0 (a loop).
        program_device(&mut sim, 2, 1, 0, 0x8086, 0x244E, 0x00, 0x060400, 0x01);
        sim.set(2, 1, 0, BRIDGE_BUS_NUMBERS, 0x0000_0202); // primary 2, secondary 0

        let devices = scan(&mut sim);
        assert_eq!(devices.len(), 3);
        let bridge = devices.find(0, 1, 0).unwrap();
        assert!(bridge.is_pci_bridge());
        assert_eq!(bridge.header_type, 0x01);
        assert_eq!(bridge.bars[0], Bar::None);
        let vga = devices.find(2, 0, 0).expect("the secondary bus was walked");
        assert_eq!(vga.bus, 2);
        assert_eq!((vga.vendor, vga.device), (0x1234, 0x5678));
        assert_eq!(vga.class_code, 0x030000);
        assert_eq!(
            vga.bars[0],
            Bar::Memory {
                base: crate::hw::pci::BusAddress::new(0xE200_0000),
                size: 0x1000,
                prefetchable: false,
                wide: false
            }
        );
        assert!(
            devices.find(2, 1, 0).is_some(),
            "the looping bridge itself is listed"
        );

        // The bridge's registers past its two BAR slots were never probed.
        assert!(sim
            .writes
            .iter()
            .all(|(a, _)| !(a.bus == 0 && a.dev == 1 && a.offset >= BRIDGE_BUS_NUMBERS)));
        assert_eq!(sim.raw(0, 1, 0, BRIDGE_BUS_NUMBERS), 0x0002_0200);
    }

    /// The interrupt registers (line at 0x3C, pin at 0x3D) decode into the device record;
    /// pin 0 is a device that does not interrupt, 0xFF line is unassigned.
    #[test]
    fn interrupt_pin_and_line_decode() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 9, 0, 0x10EC, 0x8139, 0x01, 0x020000, 0x00);
        set_interrupts(&mut sim, 0, 9, 0, 0x05, 0x03);
        program_device(&mut sim, 0, 10, 0, 0x8086, 0x1237, 0x02, 0x060100, 0x00);
        set_interrupts(&mut sim, 0, 10, 0, 0xFF, 0x00);

        let devices = scan(&mut sim);
        let nic = devices.find(0, 9, 0).unwrap();
        assert_eq!(nic.interrupt_pin, 0x03);
        assert_eq!(nic.interrupt_line, 0x05);
        let isa = devices.find(0, 10, 0).unwrap();
        assert_eq!(isa.interrupt_pin, 0x00);
        assert_eq!(isa.interrupt_line, 0xFF);
    }

    /// The development machine's PCI bus (the QEMU pc machine) as its boot report showed it,
    /// replayed through the simulated config space: five functions, and the one interrupt pin
    /// in use routes to ISA IRQ 10 through PIRQB.
    #[test]
    fn the_development_machine_enumerates_as_its_boot_reported() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 0, 0, 0x8086, 0x1237, 0x02, 0x060000, 0x00); // host bridge
                                                                                 // The ISA bridge,
                                                                                 // multifunction.
        program_device(&mut sim, 0, 1, 0, 0x8086, 0x7000, 0x00, 0x060100, 0x80);
        program_device(&mut sim, 0, 1, 1, 0x8086, 0x7010, 0x00, 0x010180, 0x00); // IDE
        program_device(&mut sim, 0, 1, 3, 0x8086, 0x7113, 0x03, 0x068000, 0x00); // PM
        sim.set(0, 1, 3, INTERRUPT_LINE, 0x0100); // pin 1, line unassigned
        program_device(&mut sim, 0, 2, 0, 0x1234, 0x1111, 0x02, 0x030000, 0x00); // VGA
                                                                                 // The ISA bridge's
                                                                                 // PIRQ route
                                                                                 // controls: B ->
                                                                                 // IRQ 10, the rest
                                                                                 // disabled.
        sim.set(0, 1, 0, PIRQ_ROUTE_CONTROL, 0x8080_0A80);

        let devices = scan(&mut sim);
        assert_eq!(devices.len(), 5);
        let expected = [
            (0, 0, 0, 0x8086, 0x1237, 0x060000, 0x02, 0),
            (0, 1, 0, 0x8086, 0x7000, 0x060100, 0x00, 0),
            (0, 1, 1, 0x8086, 0x7010, 0x010180, 0x00, 0),
            (0, 1, 3, 0x8086, 0x7113, 0x068000, 0x03, 1),
            (0, 2, 0, 0x1234, 0x1111, 0x030000, 0x02, 0),
        ];
        for (d, e) in devices.iter().zip(expected) {
            assert_eq!(
                (
                    d.bus,
                    d.dev,
                    d.func,
                    d.vendor,
                    d.device,
                    d.class_code,
                    d.revision,
                    d.interrupt_pin
                ),
                e,
                "the scan must reproduce the boot report's device"
            );
        }

        let routes = PirqRoutes::read(&mut sim, &devices).expect("the ISA bridge is there");
        assert_eq!(routes.0, [0x80, 0x0A, 0x80, 0x80]);
        assert_eq!(route(0, 1, 3, 1, &routes), Some(10));
        assert_eq!(route(0, 2, 0, 1, &routes), None, "PIRQA is disabled");
    }
}
