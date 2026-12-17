//! PCI bus enumeration: the configuration-space seam, the bus walk, the device records, and
//! PIRQ interrupt routing.
//!
//! Configuration space is reached through the [`ConfigIo`] seam — dword reads and writes of
//! one function's registers, addressed by [`ConfigAddress`]. On target the seam is
//! configuration mechanism #1's address and data ports; the host tests run it against a
//! simulated config space.
//!
//! [`scan`] walks bus 0's 32 devices — all eight functions of a multifunction device (header
//! type bit 7), function 0 only otherwise — and recurses into PCI-to-PCI bridges (class 0x06,
//! subclass 0x04) through the secondary-bus register, so every reachable function lands in the
//! fixed-capacity [`Devices`] table with its IDs, revision, 24-bit class code, header type,
//! sized BARs (a 64-bit memory BAR consumes two slots and keeps its 64-bit [`BusAddress`]; the
//! function's decoding is off while they are probed), and interrupt pin/line. An empty slot
//! reads vendor 0xFFFF and is skipped.
//!
//! [`capabilities`] walks a function's capability list; [`Msi`] and [`MsiX`] parse and program
//! the two message-signalled interrupt capabilities with the [`MsiMessage`] a local APIC takes.
//! They are the PnP and xHCI slices' helpers: nothing enables MSI at boot.
//!
//! Interrupt routing starts at the ISA bridge's four PIRQ route-control registers (class 0x06,
//! subclass 0x01, config offsets 0x60-0x63): on bus 0 a device's pin selects the PIRQ line by
//! the platform's rotation `(dev + pin - 1) mod 4`, and the line's byte gives the ISA IRQ
//! unless its bit 7 disables the line. [`set_route`] records explicit per-device overrides
//! (the seam a firmware routing table feeds), consulted before that default.

// The boot calls [`init`], which fills the scan table and the routes; the routing override
// table is the later slices' seam, so the target build sees no caller for it yet.
#![cfg_attr(not(test), allow(dead_code))]

mod bar;
mod bus_data;
mod caps;
pub(crate) mod config;
mod msi;
mod msix;
mod routing;
mod scan;
#[cfg(test)]
pub(crate) mod testkit;

pub use bar::Bar;
#[allow(unused_imports)] // the PnP slices read memory BARs; tests only so far
pub use bar::BusAddress;
// The HAL exports and the IDE driver reach these; both are target-only.
#[cfg(target_arch = "x86")]
pub use bus_data::{get_bus_data, get_bus_data_by_offset, set_bus_data, set_bus_data_by_offset};
// The capability list, MSI and MSI-X: the PnP and xHCI slices' seam, no caller yet.
#[allow(unused_imports)]
pub use caps::{
    capabilities,
    find_capability,
    Capability,
    CAP_MSI,
    CAP_MSIX,
    CAP_PCI_EXPRESS,
    CAP_POWER_MANAGEMENT,
};
#[allow(unused_imports)]
pub use config::Function;
#[cfg(target_arch = "x86")]
pub use config::{ConfigAddress, ConfigIo, PortsConfig};
#[allow(unused_imports)]
pub use msi::{Delivery, Destination, Msi, MsiError, MsiMessage};
#[allow(unused_imports)]
pub use msix::{MsiX, MsixRegion, MsixRegisters};
#[cfg(test)] // the later slices' seam: only tests set a route so far
pub use routing::set_route;
pub use routing::{route, PirqRoutes};
#[cfg(test)] // the boot scans with `scan_into`
pub use scan::scan;
pub use scan::{Device, Devices, MAX_DEVICES};

use crate::sync::{InitOnce, StaticBuf};

// The boot's scan table lives in bss, not on the boot stack (a 40 KiB stack local would
// overflow it into the frame table beside it): the scan fills the static buffer directly.
static SCAN: StaticBuf<Devices> = StaticBuf::new(Devices::new());
static SCAN_REF: InitOnce<&'static Devices> = InitOnce::new();
static ROUTES: InitOnce<Option<PirqRoutes>> = InitOnce::new();

/// The devices the boot scan found ([`init`]).
pub fn devices() -> &'static Devices {
    // A boot whose `subsys=` left the scan out has no table: a reach for it (a driver's
    // HalGetBusData, a device's bring-up) would answer "no device" where the machine has one.
    crate::boot::subsys::require(crate::boot::subsys::Subsystem::Pci, "the PCI device table");
    SCAN_REF.get()
}

/// The ISA bridge's PIRQ routes the boot read; `None` when the bus has no ISA bridge.
pub fn routes() -> Option<&'static PirqRoutes> {
    ROUTES.get().as_ref()
}

/// Scan the PCI bus at boot, over the config address/data ports, keep the device table and the
/// PIRQ routes for the later driver slices, and report the enumeration on COM1.
#[cfg(target_arch = "x86")]
pub fn init() {
    let mut cfg = PortsConfig::new(crate::hal::Ports);
    let devices = SCAN.take();
    scan::scan_into(&mut cfg, devices);
    SCAN_REF.set(&*devices);
    let routes = PirqRoutes::read(&mut cfg, devices);
    crate::klog!(Debug, "pci", sos, "pci: {} devices", devices.len());
    for d in devices.iter() {
        let irq = if d.interrupt_pin == 0 {
            None
        } else {
            routes
                .as_ref()
                .and_then(|r| route(d.bus, d.dev, d.func, d.interrupt_pin, r))
        };
        crate::klog!(
            Debug,
            "pci",
            "pci: {:02x}:{:02x}.{} {:04x}:{:04x} class {:06x} rev {:02x} pin {} irq {}",
            d.bus,
            d.dev,
            d.func,
            d.vendor,
            d.device,
            d.class_code,
            d.revision,
            d.interrupt_pin,
            Irq(irq)
        );
    }
    ROUTES.set(routes);
}

/// A function's routed line as the scan's report shows it: its number, or `-` for none.
struct Irq(Option<u8>);

impl core::fmt::Display for Irq {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Some(irq) => write!(f, "{irq}"),
            None => f.write_str("-"),
        }
    }
}
