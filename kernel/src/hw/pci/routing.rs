//! PIRQ interrupt routing: the ISA bridge's route-control registers, the platform's rotation,
//! and the explicit per-device overrides.

use core::sync::atomic::{AtomicU32, Ordering};

use super::config::{ConfigAddress, ConfigIo, PIRQ_ROUTE_CONTROL};
use super::scan::Devices;

/// The four PIRQ route-control registers of the ISA bridge (config offsets 0x60-0x63): one
/// byte per PIRQ line, its low nibble the ISA IRQ the line routes to, bit 7 set when the line
/// is disabled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PirqRoutes(pub [u8; 4]);

impl PirqRoutes {
    /// Read the route-control registers from the ISA bridge (class 0x06, subclass 0x01) on
    /// bus 0, as the scan found it. `None` when the bus has no ISA bridge.
    pub fn read<C: ConfigIo>(cfg: &mut C, devices: &Devices) -> Option<PirqRoutes> {
        let bridge = devices.iter().find(|d| d.bus == 0 && d.is_isa_bridge())?;
        let dword = cfg.read_config(ConfigAddress::new(
            0,
            bridge.dev,
            bridge.func,
            PIRQ_ROUTE_CONTROL,
        ));
        Some(PirqRoutes([
            dword as u8,
            (dword >> 8) as u8,
            (dword >> 16) as u8,
            (dword >> 24) as u8,
        ]))
    }
}

/// Route a device's interrupt pin to an ISA IRQ.
///
/// The explicit override table ([`set_route`]) is consulted first. Otherwise, on bus 0 the
/// slot/pin pair selects a PIRQ line by the rotation `(dev + pin - 1) mod 4`, and the line's
/// route-control byte gives the IRQ: `None` when the line is disabled (bit 7 set) or its IRQ
/// nibble is zero. Any other bus routes `None` for now (bridged devices' routing comes from a
/// firmware table through the override seam), and so does a device with no pin (pin 0).
pub fn route(bus: u8, dev: u8, func: u8, pin: u8, routes: &PirqRoutes) -> Option<u8> {
    if let Some(irq) = routed_override(bus, dev, func, pin) {
        return Some(irq);
    }
    if bus != 0 || pin == 0 {
        return None;
    }
    let control = routes.0[(dev as usize + pin as usize - 1) % 4];
    if control & 0x80 != 0 {
        return None; // the PIRQ line is disabled
    }
    let irq = control & 0x0F;
    if irq == 0 {
        None
    } else {
        Some(irq)
    }
}

/// The override table's capacity.
const MAX_OVERRIDES: usize = 16;

// One packed override per slot (the target is 32-bit, so the entry fits one atomic word):
// bits 0-7 bus, 8-12 device, 13-15 function, 16-18 pin, 19-22 the ISA IRQ, bit 23 set while
// the slot is in use; zero is a free slot.
const OVERRIDE_USED: u32 = 1 << 23;
const OVERRIDE_KEY: u32 = 0x0007_FFFF; // the bus/dev/func/pin bits (0-18)
const OVERRIDE_IRQ: u32 = 0xF << 19;

static ROUTE_OVERRIDES: [AtomicU32; MAX_OVERRIDES] = [const { AtomicU32::new(0) }; MAX_OVERRIDES];

fn override_key(bus: u8, dev: u8, func: u8, pin: u8) -> u32 {
    bus as u32
        | (dev as u32 & 0x1F) << 8
        | (func as u32 & 0x7) << 13
        | (pin as u32 & 0x7) << 16
        | OVERRIDE_USED
}

/// Record an explicit route for one device pin, consulted before the PIRQ default:
/// `Some(irq)` overrides the default (including on secondary buses), `None` clears the
/// override so the default applies again. A full table drops new entries.
pub fn set_route(bus: u8, dev: u8, func: u8, pin: u8, irq: Option<u8>) {
    let key = override_key(bus, dev, func, pin);
    for slot in ROUTE_OVERRIDES.iter() {
        let mut current = slot.load(Ordering::Relaxed);
        loop {
            let in_use = current & OVERRIDE_USED != 0;
            let matches = in_use && current & OVERRIDE_KEY == key & OVERRIDE_KEY;
            let free = current == 0;
            if matches || (free && irq.is_some()) {
                let new = match irq {
                    Some(irq) => key | (irq as u32 & 0xF) << 19,
                    None => 0,
                };
                match slot.compare_exchange_weak(current, new, Ordering::Relaxed, Ordering::Relaxed)
                {
                    Ok(_) => return,
                    Err(actual) => current = actual,
                }
            } else {
                break;
            }
        }
    }
}

fn routed_override(bus: u8, dev: u8, func: u8, pin: u8) -> Option<u8> {
    let key = override_key(bus, dev, func, pin);
    for slot in ROUTE_OVERRIDES.iter() {
        let current = slot.load(Ordering::Relaxed);
        if current & OVERRIDE_USED != 0 && current & OVERRIDE_KEY == key & OVERRIDE_KEY {
            return Some(((current & OVERRIDE_IRQ) >> 19) as u8);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::pci::scan;
    use crate::hw::pci::testkit::*;

    /// The PIRQ route-control registers (0x60-0x63) are read from the ISA bridge (class
    /// 0x06, subclass 0x01) on bus 0; without one there are no routes.
    #[test]
    fn pirq_routes_are_read_from_the_isa_bridge() {
        let mut sim = SimConfig::new();
        program_device(&mut sim, 0, 7, 0, 0x8086, 0x7000, 0x02, 0x060100, 0x00);
        // PIRQA=5, PIRQB=10, PIRQC=11, PIRQD disabled.
        sim.set(0, 7, 0, PIRQ_ROUTE_CONTROL, 0x800B_0A05);
        let devices = scan(&mut sim);
        let routes = PirqRoutes::read(&mut sim, &devices).expect("the ISA bridge is present");
        assert_eq!(routes, PirqRoutes([0x05, 0x0A, 0x0B, 0x80]));

        let none = scan(&mut SimConfig::new());
        assert!(PirqRoutes::read(&mut sim, &none).is_none());
    }

    /// On bus 0 the slot/pin pair selects the PIRQ line by the rotation (dev + pin - 1)
    /// mod 4, and the route-control byte's low nibble is the ISA IRQ (reserved bits
    /// ignored); a disabled line (bit 7) or a zero nibble routes nowhere, and so does any
    /// other bus or a device with no pin.
    #[test]
    fn the_pirq_rotation_routes_slot_and_pin_to_an_irq() {
        let routes = PirqRoutes([0x05, 0x80, 0x0B, 0x00]);
        assert_eq!(route(0, 0, 0, 1, &routes), Some(5)); // slot 0 INTA -> PIRQA
        assert_eq!(route(0, 1, 0, 1, &routes), None); // slot 1 INTA -> PIRQB, disabled
        assert_eq!(route(0, 2, 0, 1, &routes), Some(11)); // slot 2 INTA -> PIRQC
        assert_eq!(route(0, 3, 0, 1, &routes), None); // slot 3 INTA -> PIRQD, zero nibble
                                                      // The rotation wraps: slot 4 INTA is PIRQA
                                                      // again, and slot 5 INTD too.
        assert_eq!(route(0, 4, 0, 1, &routes), Some(5));
        assert_eq!(route(0, 5, 0, 4, &routes), Some(5));
        // Pins rotate within a slot: slot 0 INTB is PIRQB (disabled), INTC is PIRQC.
        assert_eq!(route(0, 0, 0, 2, &routes), None);
        assert_eq!(route(0, 0, 0, 3, &routes), Some(11));
        // Reserved bits in the route byte do not affect the IRQ nibble.
        assert_eq!(
            route(0, 0, 0, 1, &PirqRoutes([0x75, 0x80, 0x0B, 0x00])),
            Some(5)
        );
        // A device without a pin, and any bus other than 0, route nowhere.
        assert_eq!(route(0, 2, 0, 0, &routes), None);
        assert_eq!(route(1, 2, 0, 1, &routes), None);
    }

    /// An explicit route override is consulted before the PIRQ default — it wins both
    /// where the default gives an IRQ and where it gives none, and on secondary buses —
    /// and clearing it restores the default.
    #[test]
    fn an_override_wins_over_the_pirq_default() {
        let routes = PirqRoutes([0x05, 0x80, 0x0B, 0x00]);

        // (0, 30, 1, 3): PIRQ index (30 + 3 - 1) mod 4 = 0, default IRQ 5.
        assert_eq!(route(0, 30, 1, 3, &routes), Some(5));
        set_route(0, 30, 1, 3, Some(9));
        assert_eq!(route(0, 30, 1, 3, &routes), Some(9), "the override wins");
        set_route(0, 30, 1, 3, None);
        assert_eq!(
            route(0, 30, 1, 3, &routes),
            Some(5),
            "cleared, the default applies"
        );

        // (0, 31, 3, 3): PIRQ index (31 + 3 - 1) mod 4 = 1, disabled by default.
        assert_eq!(route(0, 31, 3, 3, &routes), None);
        set_route(0, 31, 3, 3, Some(9));
        assert_eq!(
            route(0, 31, 3, 3, &routes),
            Some(9),
            "overrides a disabled line"
        );
        set_route(0, 31, 3, 3, None);
        assert_eq!(route(0, 31, 3, 3, &routes), None);

        // (3, 2, 0, 1): a secondary bus, no PIRQ default of its own.
        assert_eq!(route(3, 2, 0, 1, &routes), None);
        set_route(3, 2, 0, 1, Some(7));
        assert_eq!(route(3, 2, 0, 1, &routes), Some(7));
        set_route(3, 2, 0, 1, None);
        assert_eq!(route(3, 2, 0, 1, &routes), None);
    }
}
