//! On target: the real ports, the common buffer, the routed pin — the probe that claims one
//! UHCI node, brings the controller and its root hub's ports up, and registers the controller
//! in the USB registry ([`crate::hw::usb::registry`]).

use core::sync::atomic::{AtomicU32, Ordering};

use super::slots::{Claim, SlotTable};
use super::*;
use crate::dev::{routing, DeviceNode};
use crate::hal::Ports;
use crate::hw::pci::{Bar, Function, PortsConfig};
use crate::hw::usb::{hub, r#enum as usb_enum, HostController, Registry, Step};
use crate::interrupt::InterruptObject;
use crate::mem::dma::{self, CommonBuffer};

/// One claimed controller's state: the controller itself (registered in the USB registry), its
/// interrupt object, and its frame list's common buffer (kept for the controller's lifetime).
/// The slot's index in [`SLOTS`] is the controller's index in the USB registry.
struct Slot {
    controller: Option<Uhci<'static, Ports>>,
    object: Option<InterruptObject>,
    frame_list: Option<CommonBuffer>,
}

const fn empty_slots() -> [Slot; crate::hw::usb::MAX_CONTROLLERS] {
    [const {
        Slot {
            controller: None,
            object: None,
            frame_list: None,
        }
    }; crate::hw::usb::MAX_CONTROLLERS]
}

/// The controllers' slots, one per claimed node: a probe holds a slot while it runs, keeps it when
/// the node is claimed, and gives it back untouched when the node is left unclaimed.
static SLOTS: SlotTable<Slot, { crate::hw::usb::MAX_CONTROLLERS }> = SlotTable::new(empty_slots());

/// Interrupts the service routine acknowledged (the latched status it found non-zero).
static ACKS: AtomicU32 = AtomicU32::new(0);
/// Port status-change interrupts the service routine acknowledged (the root-hub ports whose
/// change bits it cleared).
static PORT_CHANGES: AtomicU32 = AtomicU32::new(0);

/// The service routine: run the controller's interrupt entry over the real ports — acknowledge
/// the latched status (the frame-list interrupt together with the status-change path) and count
/// what it found. `context` is the controller's I/O base.
fn service(_object: &InterruptObject, context: usize) -> bool {
    let base = context as u16;
    let mut uhci = Uhci::new(Ports, base);
    let event = uhci.handle_interrupt();
    if event.status != 0 {
        ACKS.fetch_add(1, Ordering::Relaxed);
    }
    if event.changed_ports != 0 {
        PORT_CHANGES.fetch_add(1, Ordering::Relaxed);
    }
    true
}

/// Bind the UHCI driver to one USB host-controller node, reporting each step on COM1 like the
/// PCI enumeration's; register the controller in `registry` when it is claimed. True when the
/// node was claimed.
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

/// Probe one node: take its I/O BAR4, build the frame list in a common buffer, run the
/// bring-up over the real ports, power up the root hub's ports, and connect the routed pin's
/// vector (the node's interrupt carries the pin's ISA line, its vector and, through
/// [`routing::line_irql`], its level). True when the node was claimed. `claim` holds the node's
/// slot: its index is the controller's registration index in the USB registry, which the
/// mass-storage slice's LUNs use to reach this controller after the enumeration. The claim is
/// committed once the node is claimed; every early return drops it, giving the slot back.
fn probe_node(
    node: &DeviceNode,
    claim: Claim<Slot, { crate::hw::usb::MAX_CONTROLLERS }>,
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
    let Bar::Io(bar4) = node.bars[4] else {
        at("has no I/O BAR4, not claimed");
        return false;
    };
    let Ok(base) = u16::try_from(bar4) else {
        at("BAR4 does not fit the port space, not claimed");
        return false;
    };
    // Take the controller over from the firmware before its reset: LEGSUP's SMIs and port
    // 60h/64h traps off, I/O decoding and bus mastering on (the frame list and TDs are DMA).
    let function = Function::new(node.address.bus, node.address.dev, node.address.func);
    let handoff = handoff::take_over(&mut PortsConfig::new(Ports), function);
    crate::klog!(
        Debug,
        "usb",
        sos,
        "usb: {:02x}:{:02x}.{} legsup {:#06x} -> {:#06x}, command {:#06x} -> {:#06x}",
        node.address.bus,
        node.address.dev,
        node.address.func,
        handoff.legsup,
        handoff::LEGSUP_RWC,
        handoff.command,
        handoff.enabled
    );
    let Some(frame_list) = dma::allocate((FRAME_LIST_BYTES + TD_AREA_BYTES + DATA_BYTES) as u32)
    else {
        at("no common buffer for the frame list, not claimed");
        return false;
    };
    // The schedule's common buffer: the frame list's 4 KiB at its start (page-aligned, so the
    // list meets its 16-byte alignment), then the TD array, then the packet staging buffer —
    // the block lives until `dma::free` and is handed out by the pool layer.
    let frame_list_bus = frame_list.bus as u32;
    let entries = crate::mem::pool::block_slice_mut::<u32>(frame_list.va, FRAME_LIST_ENTRIES);
    let tds = crate::mem::pool::block_slice_mut::<td::Td>(
        frame_list.va + FRAME_LIST_BYTES as u32,
        TD_SLOTS,
    );
    let data = crate::mem::pool::block_slice_mut::<u8>(
        frame_list.va + (FRAME_LIST_BYTES + TD_AREA_BYTES) as u32,
        DATA_BYTES,
    );
    let mut uhci = Uhci::with_schedule(
        Ports,
        base,
        frame_list_bus,
        entries,
        frame_list_bus + FRAME_LIST_BYTES as u32,
        tds,
        frame_list_bus + (FRAME_LIST_BYTES + TD_AREA_BYTES) as u32,
        data,
    );
    let mut report = |step: Step| {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: {:02x}:{:02x}.{} BAR4 {base:#06x}: {step}",
            node.address.bus,
            node.address.dev,
            node.address.func
        );
    };
    if !HostController::bring_up(&mut uhci, &mut report) {
        dma::free(frame_list.length, frame_list.bus, frame_list.va);
        return false;
    }
    // The root hub's ports, one at a time: power the port, read its status/control, report
    // connect and status-change, reset and enable it, then discover the device tree on it before
    // the next port is reset (only one device on the bus may sit at address 0, USB 2.0 §9.1.2):
    // the device is enumerated (GET_DESCRIPTOR/SET_ADDRESS/SET_CONFIGURATION over the control
    // seam), and when it is a hub, its downstream ports are brought up and each device found on
    // them is enumerated recursively, behind the hub's port path (1, 1.1, ...). Each step is
    // reported with its path; each device is assigned the next free address (1..=127). A port
    // whose device did not enumerate is disabled by the bring-up.
    let mut port_report = |step: hub::PortStep| {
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
    let mut hub_report = |step: hub::HubStep| {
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
    let mut enum_report = |path: hub::PortPath, step: usb_enum::EnumStep| {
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
    // Every enumerated device is offered to the mass-storage slice: an MSC interface
    // (class 0x08/0x06/0x50) becomes a block device in the block registry.
    let mut on_device = |controller: &mut Uhci<'static, Ports>,
                         info: &usb_enum::DeviceInfo,
                         path: hub::PortPath| {
        // A fresh no-op pump: discover's own is borrowed while this runs.
        let mut noop = |_: &mut Uhci<'static, Ports>| {};
        crate::hw::usb::msc::attach(controller, info, index, path, &mut noop);
    };
    let mut next_address = 1u8;
    let mut enumerate = |controller: &mut Uhci<'static, Ports>, port: u8| {
        // On target the controller runs by itself; the pump between completion polls is a
        // no-op.
        let mut pump = |_: &mut Uhci<'static, Ports>| {};
        hub::discover(
            controller,
            hub::PortPath::root(port),
            &mut next_address,
            &mut enum_report,
            &mut hub_report,
            &mut on_device,
            &mut pump,
        )
        .is_some()
    };
    hub::bring_up_ports(&mut uhci, &mut port_report, &mut enumerate);
    // The node is claimed from here on: keep its slot.
    let slot: &'static mut Slot = claim.commit();
    // The frame-list interrupt through the routed pin: the node's vector, the line's level.
    if let Some(interrupt) = node.interrupt {
        let level = routing::line_irql(interrupt.isa_line);
        slot.object = Some(InterruptObject::at_level(
            service,
            base as usize,
            interrupt.vector,
            level,
            false,
            false,
        ));
        let object: &'static InterruptObject = slot.object.as_ref().unwrap();
        if crate::interrupt::connect(object) {
            // A handler is there: route the controller's interrupt to its PCI pin (PIRQDEN).
            handoff::route_interrupt(&mut PortsConfig::new(Ports), function);
            crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: {:02x}:{:02x}.{} pin {} irq {} vector {:#04x} connected, pirqden set",
                node.address.bus,
                node.address.dev,
                node.address.func,
                interrupt.pin,
                interrupt.isa_line,
                interrupt.vector
            );
        } else {
            crate::klog!(
                Debug,
                "usb",
                "usb: {:02x}:{:02x}.{} vector {:#04x} connect failed",
                node.address.bus,
                node.address.dev,
                node.address.func,
                interrupt.vector
            );
        }
    }
    slot.frame_list = Some(frame_list);
    let controller: &'static mut dyn HostController = slot.controller.insert(uhci);
    let bound = registry.register(controller);
    debug_assert!(bound, "the slot came from the registry's capacity");
    true
}
