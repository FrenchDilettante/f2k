//! On target: the probe that claims one xHCI node — its memory BAR mapped, its common buffer
//! allocated, the controller brought up and its root hub's ports enumerated — and registers the
//! controller in the USB registry ([`crate::hw::usb::registry`]).
//!
//! This change runs the controller polled: no interrupt is connected, so transfers complete by
//! polling the event ring ([`super::seam`]). The interrupt-driven operation (MSI-X or the routed
//! INTx line, with the event ring drained in the service routine) is later work.

#![cfg(target_arch = "x86")]

use super::{Delay, Mmio, Xhci};
use crate::dev::DeviceNode;
use crate::hw::pci::Bar;
use crate::hw::usb::{HostController, Registry};
use crate::mem::dma::{self, CommonBuffer};

/// The mapped BAR: the controller's register block, reached with volatile accesses.
struct MappedMmio {
    /// The virtual address the BAR is mapped at.
    base: u32,
}

impl MappedMmio {
    fn new(base: u32) -> Self {
        MappedMmio { base }
    }
}

impl Mmio for MappedMmio {
    fn read32(&mut self, offset: u32) -> u32 {
        // SAFETY: the BAR is mapped for the controller's lifetime (the mapping is kept in the
        // slot), the driver owns every access to it, and the address is 4-aligned; the volatile
        // read is the HAL's own register primitive.
        unsafe { crate::hal::exports::read_register_ulong((self.base + offset) as *const u32) }
    }

    fn write32(&mut self, offset: u32, value: u32) {
        // SAFETY: as above.
        unsafe {
            crate::hal::exports::write_register_ulong((self.base + offset) as *mut u32, value)
        }
    }
}

impl Delay for MappedMmio {
    fn delay_us(&mut self, microseconds: u32) {
        crate::hal::Ports.delay_us(microseconds);
    }
}

/// A mapped BAR held until the probe commits to the node: dropping it unmaps the mapping, so
/// every early return of a failed probe releases the MMIO region pages instead of leaking them.
struct BarMapping {
    va: u32,
    armed: bool,
}

impl BarMapping {
    fn new(va: u32) -> Self {
        BarMapping { va, armed: true }
    }

    /// The mapping's address, disarming the guard: the caller keeps the mapping.
    fn keep(mut self) -> u32 {
        self.armed = false;
        self.va
    }
}

impl Drop for BarMapping {
    fn drop(&mut self) {
        if self.armed {
            dma::unmap_io_space(self.va);
        }
    }
}

/// One claimed controller's slot: the controller, its common buffer and its BAR mapping, kept
/// for the controller's lifetime.
struct Slot {
    controller: Option<Xhci<'static, MappedMmio>>,
    buffer: Option<CommonBuffer>,
    mapped: u32,
}

const fn empty_slots() -> [Slot; crate::hw::usb::MAX_CONTROLLERS] {
    [const {
        Slot {
            controller: None,
            buffer: None,
            mapped: 0,
        }
    }; crate::hw::usb::MAX_CONTROLLERS]
}

/// The controllers' slots, one per claimed node.
static SLOTS: super::super::uhci::slots::SlotTable<Slot, { crate::hw::usb::MAX_CONTROLLERS }> =
    super::super::uhci::slots::SlotTable::new(empty_slots());

/// Bind the xHCI driver to one USB host-controller node and register the controller in
/// `registry` when it is claimed. True when the node was claimed.
pub fn init(node: &DeviceNode, registry: &Registry) -> bool {
    let Some(claim) = SLOTS.claim() else {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: {:02x}:{:02x}.{} no free controller slot (all {} used), not claimed",
            node.address.bus,
            node.address.dev,
            node.address.func,
            crate::hw::usb::MAX_CONTROLLERS
        );
        return false;
    };
    probe_node(node, claim, registry)
}

/// Probe one node: map its memory BAR, allocate the common buffer, bring the controller up,
/// enumerate the root hub's ports, and register the controller. `claim` holds the node's slot;
/// it is committed once the node is claimed and dropped otherwise.
fn probe_node(
    node: &DeviceNode,
    claim: super::super::uhci::slots::Claim<Slot, { crate::hw::usb::MAX_CONTROLLERS }>,
    registry: &Registry,
) -> bool {
    let index = claim.index();
    let at = |what: &str| {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: {:02x}:{:02x}.{} {what}",
            node.address.bus,
            node.address.dev,
            node.address.func
        )
    };
    let Bar::Memory { base, size, .. } = node.bars[0] else {
        at("has no memory BAR0, not claimed");
        return false;
    };
    let Some(phys) = base.phys() else {
        at("BAR0 lies above 4 GiB, not claimed");
        return false;
    };
    let Some(mapped) = dma::map_io_space(phys.as_u64(), size as u32, false) else {
        at("BAR0 does not map, not claimed");
        return false;
    };
    // Held until the node is claimed: every failure path below drops it and unmaps the BAR.
    let mapping = BarMapping::new(mapped);
    // Memory decoding and bus mastering on: the registers are memory-mapped and the rings,
    // contexts and staging buffer are DMA.
    let function =
        crate::hw::pci::Function::new(node.address.bus, node.address.dev, node.address.func);
    let mut config = crate::hw::pci::PortsConfig::new(crate::hal::Ports);
    let command = crate::hw::pci::config::read_command(&mut config, function);
    let enabled = command
        | crate::hw::pci::config::COMMAND_MEMORY_SPACE
        | super::super::uhci::handoff::COMMAND_BUS_MASTER;
    if enabled != command {
        crate::hw::pci::config::write_command(&mut config, function, enabled);
    }
    let mut mmio = MappedMmio::new(mapped);
    let Some(geom) = Xhci::read_geometry(&mut mmio) else {
        at("capability registers answer nonsense, not claimed");
        return false;
    };
    crate::klog!(
        Debug,
        "usb",
        sos,
        "usb: {:02x}:{:02x}.{} xhci version {:#06x}, {} ports, {} slots, {} contexts, page {}",
        node.address.bus,
        node.address.dev,
        node.address.func,
        geom.version,
        geom.ports,
        geom.slots,
        geom.context_size,
        geom.page_size
    );
    let bytes = super::memory_bytes(&geom);
    let Some(buffer) = dma::allocate(bytes as u32) else {
        at("no common buffer, not claimed");
        return false;
    };
    let mem = crate::mem::pool::block_slice_mut::<u8>(buffer.va, bytes);
    let Some(mut xhci) = Xhci::new(mmio, geom, buffer.bus, mem) else {
        dma::free(buffer.length, buffer.bus, buffer.va);
        at("common buffer unusable, not claimed");
        return false;
    };
    let mut report = |step: super::super::Step| {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: {:02x}:{:02x}.{} BAR0 {mapped:#010x}: {step}",
            node.address.bus,
            node.address.dev,
            node.address.func
        );
    };
    if !HostController::bring_up(&mut xhci, &mut report) {
        dma::free(buffer.length, buffer.bus, buffer.va);
        at("bring-up failed, not claimed");
        return false;
    }
    crate::klog!(
        Debug,
        "usb",
        sos,
        "usb: {:02x}:{:02x}.{} xhci running, {} ports, polled",
        node.address.bus,
        node.address.dev,
        node.address.func,
        geom.ports
    );
    // The root hub's ports, one at a time, each device enumerated through the existing path and
    // offered to the mass-storage and HID class drivers.
    let mut port_report = |step: super::super::hub::PortStep| {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: {:02x}:{:02x}.{} port {}: {step}",
            node.address.bus,
            node.address.dev,
            node.address.func,
            step.port()
        );
    };
    let mut hub_report = |step: super::super::hub::HubStep| {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: {:02x}:{:02x}.{} port {}: {step}",
            node.address.bus,
            node.address.dev,
            node.address.func,
            step.path()
        );
    };
    let mut enum_report = |path: super::super::hub::PortPath,
                           step: super::super::r#enum::EnumStep| {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: {:02x}:{:02x}.{} port {path}: {step}",
            node.address.bus,
            node.address.dev,
            node.address.func
        );
    };
    let mut on_device = |controller: &mut Xhci<'static, MappedMmio>,
                         info: &super::super::r#enum::DeviceInfo,
                         path: super::super::hub::PortPath| {
        let mut noop = |_: &mut Xhci<'static, MappedMmio>| {};
        crate::hw::usb::msc::attach(controller, info, index, path, &mut noop);
        if let Some(device) = crate::hw::usb::hid::attach(controller, info, index, &mut noop) {
            crate::hw::usb::hid::claim(device, path, info);
        }
    };
    let mut next_address = 1u8;
    let mut enumerate = |controller: &mut Xhci<'static, MappedMmio>, port: u8| {
        let mut pump = |_: &mut Xhci<'static, MappedMmio>| {};
        super::super::hub::discover(
            controller,
            super::super::hub::PortPath::root(port),
            &mut next_address,
            &mut enum_report,
            &mut hub_report,
            &mut on_device,
            &mut pump,
        )
        .is_some()
    };
    super::super::hub::bring_up_ports(&mut xhci, &mut port_report, &mut enumerate);
    // The node is claimed from here on: keep its slot.
    let slot: &'static mut Slot = claim.commit();
    slot.buffer = Some(buffer);
    slot.mapped = mapping.keep();
    let controller: &'static mut dyn HostController = slot.controller.insert(xhci);
    let bound = registry.register(controller);
    debug_assert!(bound, "the slot came from the registry's capacity");
    true
}
