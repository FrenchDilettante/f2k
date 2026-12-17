//! The USB host controller drivers and the seam they share.
//!
//! - [`HostController`]: the trait every host controller driver implements — bring-up/reset, the
//!   root hub's port count and per-port status/reset/enable/power operations, URB-shaped transfer
//!   submission and completion, and the interrupt/status-change entry. The later slices (hub, mass
//!   storage, HID) consume the controllers only through this seam, like the storage drivers sit
//!   behind [`crate::block::BlockDevice`] and the interrupt chips behind
//!   [`crate::interrupt::Controller`].
//! - [`uhci`]: the UHCI driver (PCI class 0x0C0300/0x0C0310), the first implementation, generic
//!   over its register access ([`crate::hal::Io`]) so the host tests run it over a simulated
//!   register file.
//! - [`xhci`]: the xHCI driver (PCI class 0x0C0330), generic over its memory-mapped register access
//!   ([`xhci::Mmio`]) so the host tests run it over a simulated register file. This change covers
//!   the controller bring-up, the root-hub ports, device slots and control transfers — what the
//!   enumeration path needs; bulk and interrupt endpoints are later work.
//! - [`hub`]: the hub driver — the root hub's port bring-up (power on each root-hub port, read its
//!   status/control, report connect and status-change, then reset and enable) and the external
//!   hubs: a hub's class descriptor, its downstream ports' power/reset/enable sequencing (status
//!   polled through GET_PORT_STATUS), and the recursive discovery of the devices behind them.
//! - [`r#enum`]: device enumeration on a connected port — GET_DESCRIPTOR/SET_ADDRESS/
//!   SET_CONFIGURATION over the control seam, which [`hub`]'s discovery drives at every level of a
//!   hub tree.
//! - [`msc`]: USB mass storage — the bulk-only transport (CBW/CSW) and the SCSI transparent command
//!   set over a bulk pipe, registered as a [`crate::block::BlockDevice`].
//! - [`hid`]: USB HID — the boot-protocol keyboard and mouse: an enumerated device's HID interface
//!   (class 0x03) is claimed, put in the boot protocol, and its interrupt-IN reports decoded into
//!   input events on the console's key-event seam.
//! - [`wait`]: the wait for a submitted transfer every caller shares — bounded in time, the
//!   transfer cancelled when the bound runs out so the controller stays usable.
//! - the registry of bound controllers ([`registry`]), one per claimed PCI function.
//!
//! The binding itself is the device tree's ([`crate::dev`]): when the tree is filled from the
//! boot's PCI scan, [`init`] dispatches every node by its class code — 0x0C0300/0x0C0310 to the
//! UHCI driver, 0x0C0330 to the xHCI driver. EHCI (0x0C0320) is a documented seam: [`init`]
//! reports a node of its class on COM1 and claims nothing yet.

// The seam's full surface (the URB-shaped transfer types, the registry's accessors) serves the
// later slices (hub, mass storage, HID); the target build sees no caller for all of it yet.
#![cfg_attr(not(test), allow(dead_code))]

pub mod r#enum;
pub mod hid;
pub mod hub;
pub mod msc;
pub mod uhci;
pub mod wait;
pub mod xhci;

use core::fmt;

use crate::sync::spin::SpinLock;
use crate::sync::SyncCell;

/// The EHCI class code: base 0x0C, subclass 0x03, prog IF 0x20. A documented seam: no driver yet.
pub const CLASS_EHCI: u32 = 0x0C_03_20;

/// How many host controllers the registry holds: one per claimed PCI function.
pub const MAX_CONTROLLERS: usize = 4;

// --- The seam's port status (controller-neutral) ------------------------------------------------

// The seam's port flags. They are no controller's register layout: each driver translates its
// own port register into them (the UHCI driver its PORTSC, [`uhci::port`]; a later OHCI, EHCI
// or xHCI driver its own; the hub class driver keeps wPortStatus/wPortChange in
// [`hub::HubPortStatus`]), so the code above the seam never depends on one controller's bits.

/// A device is currently connected to the port.
pub const PORT_CURRENT_CONNECT: u16 = 1 << 0;
/// The connect status changed since the change was last acknowledged.
pub const PORT_CONNECT_CHANGE: u16 = 1 << 1;
/// The port is enabled (transfers may run on it).
pub const PORT_ENABLED: u16 = 1 << 2;
/// The enable status changed since the change was last acknowledged.
pub const PORT_ENABLE_CHANGE: u16 = 1 << 3;
/// The connected device is low speed.
pub const PORT_LOW_SPEED: u16 = 1 << 4;
/// A port reset is being driven.
pub const PORT_RESET: u16 = 1 << 5;
/// The port is suspended.
pub const PORT_SUSPEND: u16 = 1 << 6;
/// The port is powered (always, on a controller whose ports have no power switch).
pub const PORT_POWER: u16 = 1 << 7;
/// The two change flags.
pub const PORT_CHANGE_BITS: u16 = PORT_CONNECT_CHANGE | PORT_ENABLE_CHANGE;

/// One root-hub port's status, controller-neutral: the seam's `PORT_*` flags the driver
/// translated its register into, plus that register's own word as read, for the log only.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PortStatus {
    flags: u16,
    raw: u16,
}

impl PortStatus {
    /// The seam's flags `flags`, translated from the controller's register word `raw`.
    pub const fn new(flags: u16, raw: u16) -> Self {
        PortStatus { flags, raw }
    }

    /// The seam's flags alone (a controller with no register word of its own to show).
    pub const fn from_flags(flags: u16) -> Self {
        PortStatus { flags, raw: flags }
    }

    /// The seam's `PORT_*` flags.
    pub const fn flags(self) -> u16 {
        self.flags
    }

    /// The controller's own register word as read (UHCI: PORTSC), for the log: its bits are the
    /// controller's, not the seam's.
    pub const fn raw(self) -> u16 {
        self.raw
    }

    /// A device is currently connected to the port.
    pub const fn connected(self) -> bool {
        self.flags & PORT_CURRENT_CONNECT != 0
    }

    /// The connect status changed since the change was last acknowledged.
    pub const fn connect_change(self) -> bool {
        self.flags & PORT_CONNECT_CHANGE != 0
    }

    /// The port is enabled (transfers may run on it).
    pub const fn enabled(self) -> bool {
        self.flags & PORT_ENABLED != 0
    }

    /// The enable status changed since the change was last acknowledged.
    pub const fn enable_change(self) -> bool {
        self.flags & PORT_ENABLE_CHANGE != 0
    }

    /// The connected device is a low-speed device.
    pub const fn low_speed(self) -> bool {
        self.flags & PORT_LOW_SPEED != 0
    }

    /// A port reset is being driven.
    pub const fn resetting(self) -> bool {
        self.flags & PORT_RESET != 0
    }

    /// The port is suspended.
    pub const fn suspended(self) -> bool {
        self.flags & PORT_SUSPEND != 0
    }

    /// The port is powered.
    pub const fn powered(self) -> bool {
        self.flags & PORT_POWER != 0
    }
}

// --- The URB-shaped transfer seam ---------------------------------------------------------------

/// One transfer's data and direction.
pub enum Transfer<'a> {
    /// Device to host: fill the buffer.
    In(&'a mut [u8]),
    /// Host to device: send the buffer's contents.
    Out(&'a [u8]),
}

/// A USB transfer request (URB-shaped): the device address, the endpoint, and the data.
pub struct Urb<'a> {
    /// The device's address (0 at the root hub's ports before it is assigned one).
    pub address: u8,
    /// The endpoint number (bit 7 set for an IN endpoint).
    pub endpoint: u8,
    /// The data and direction.
    pub transfer: Transfer<'a>,
}

/// Why a transfer could not be submitted. Each condition is its own variant, so a caller can
/// tell "try again once the outstanding transfer is done" from "this will never run".
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UrbError {
    /// A transfer is already outstanding on the controller (it runs one at a time): poll it to
    /// its completion or [`HostController::cancel`] it first.
    Busy,
    /// The transfer is larger than the controller can run as one (its descriptors or staging
    /// buffer cannot hold it): split it.
    TooLarge,
    /// The URB is malformed: a control transfer without its 8-byte SETUP packet, or an empty
    /// bulk transfer.
    Invalid,
    /// The controller runs no transfers: it has no schedule, or it is halted or faulted.
    NotRunning,
    /// The port the device sits on is not enabled.
    NotEnabled,
}

/// How a submitted transfer completed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CompletionStatus {
    /// The transfer completed.
    Completed,
    /// The device stalled the endpoint.
    Stalled,
    /// The transfer failed on the bus (CRC/timeout after the retries, babble), or the controller
    /// halted or faulted under it.
    Error,
    /// The transfer was abandoned by [`HostController::cancel`] before it completed.
    Cancelled,
    /// The transfer did not complete within its caller's time bound and was cancelled
    /// ([`wait::await_completion`]); never reported by a controller itself.
    TimedOut,
}

/// A submitted transfer's completion.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Completion {
    /// The device address the transfer ran on.
    pub address: u8,
    /// The endpoint it ran on.
    pub endpoint: u8,
    /// How it ended.
    pub status: CompletionStatus,
    /// How many bytes moved.
    pub transferred: u32,
}

// --- The interrupt/status-change entry ----------------------------------------------------------

/// What one interrupt entry found and acknowledged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct InterruptEvent {
    /// The controller's latched status as the entry read it (acknowledged by the entry).
    pub status: u32,
    /// Bit `port - 1` set for every root-hub port whose change bits the entry acknowledged.
    pub changed_ports: u32,
}

// --- The bring-up steps --------------------------------------------------------------------------

/// One bring-up step, reported as the sequence runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The capability registers read at probe: the command and status registers as the function
    /// left them.
    Capabilities { command: u16, status: u16 },
    /// The controller halted (the run bit cleared).
    Halted,
    /// The global reset issued.
    GlobalReset,
    /// The host controller reset completed or not.
    HostReset { completed: bool },
    /// The frame list built and its base register pointed at it.
    FrameList { bus: u32, entries: usize },
    /// The interrupt enables written.
    Interrupts { mask: u16 },
    /// The controller running, at the frame number it reports.
    Running { frame_number: u16 },
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::Capabilities { command, status } => {
                write!(f, "usbcmd {command:#06x} usbsts {status:#06x}")
            }
            Step::Halted => f.write_str("halted"),
            Step::GlobalReset => f.write_str("global reset issued"),
            Step::HostReset { completed } => {
                write!(
                    f,
                    "host controller reset {}",
                    if *completed { "done" } else { "stuck" }
                )
            }
            Step::FrameList { bus, entries } => {
                write!(f, "frame list at {bus:#010x}, {entries} entries")
            }
            Step::Interrupts { mask } => write!(f, "interrupts enabled {mask:#06x}"),
            Step::Running { frame_number } => write!(f, "running, frame {frame_number}"),
        }
    }
}

// --- The host controller seam -------------------------------------------------------------------

/// A USB host controller: the seam the hub, mass-storage and HID slices drive, whatever the
/// controller's register block is. The UHCI driver ([`uhci`]) is the first implementation.
///
/// Controllers are bound once at boot and kept for the kernel's lifetime, so the operations
/// take `&mut self` and the controller may be shared as a static.
pub trait HostController: Send {
    /// Bring the controller from "claimed" up to a running (empty) schedule: reset it, build its
    /// schedule, enable its interrupt sources, start it — each step reported through `report`.
    /// False when the controller never came up.
    fn bring_up(&mut self, report: &mut dyn FnMut(Step)) -> bool;

    /// Reset the controller (the host controller reset). False when it never completes.
    fn reset(&mut self) -> bool;

    /// How many root-hub ports the controller carries.
    fn port_count(&self) -> u8;

    /// Read one root-hub port's status/control (1-based `port`).
    fn port_status(&mut self, port: u8) -> PortStatus;

    /// Power one root-hub port on or off.
    fn port_power(&mut self, port: u8, on: bool);

    /// Reset one root-hub port. False when the reset never completes.
    fn port_reset(&mut self, port: u8) -> bool;

    /// Enable or disable one root-hub port.
    fn port_enable(&mut self, port: u8, on: bool);

    /// Submit one transfer. The controller queues it and reports its completion through
    /// [`HostController::poll_completion`]. Nothing borrowed from the URB is stored past this
    /// call: the IN data stage's destination is handed over again at each poll, so the caller
    /// keeps the URB's buffer alive across the submit→poll sequence by construction.
    fn submit(&mut self, urb: &Urb<'_>) -> Result<(), UrbError>;

    /// The next completed transfer, if one is done. None while transfers are outstanding or the
    /// controller runs none. `in_dest` is the submitted URB's data stage (the buffer's bytes
    /// after the SETUP packet): a completed IN transfer's data is copied into it here, so the
    /// caller passes the live buffer's slice at every poll. A controller that halted or faulted
    /// fails the outstanding transfer here at once ([`CompletionStatus::Error`]) rather than
    /// leaving it to its caller's timeout.
    fn poll_completion(&mut self, in_dest: &mut [u8]) -> Option<Completion>;

    /// Abandon the outstanding transfer, if any, so the controller accepts the next one: the
    /// transfer is taken off the schedule, and its descriptors and staging memory are not
    /// reused before the controller can no longer be executing them. Returns the abandoned
    /// transfer's completion ([`CompletionStatus::Cancelled`], `transferred` the bytes the
    /// controller confirmed moved before the cancel; no IN data is copied back), or None when
    /// nothing was outstanding.
    ///
    /// The data toggle afterwards: the host side has advanced by the packets the controller
    /// confirmed, and no further. A packet the controller had on the wire at the cancel may or
    /// may not have reached the device, so the device's toggle can differ from the host's by
    /// one: before the endpoint is trusted again, the caller resynchronizes both sides —
    /// CLEAR_FEATURE(ENDPOINT_HALT) to the device (which returns its toggle to DATA0, USB 2.0
    /// §9.4.5), then [`HostController::reset_toggle`] — as the bulk-only transport's reset
    /// recovery does. A [`HostController::reset_toggle`] made after the cancel always takes
    /// effect for the endpoint's next transfer: nothing of the abandoned transfer touches the
    /// toggle later.
    fn cancel(&mut self) -> Option<Completion>;

    /// Wait at least `microseconds` on the controller's clock: real time on target (the
    /// performance counter), simulated time in the host tests. The time base the callers'
    /// transfer timeouts ([`wait`]) count in, so they bound a wait in time, not in polls. It
    /// busy-waits, yielding nothing.
    fn delay_us(&mut self, microseconds: u32);

    /// Return one endpoint's data toggle to DATA0 on the host side: `address` is the device,
    /// `endpoint` the endpoint number with bit 7 set for IN (the two directions toggle
    /// independently). The device side resets its own toggle after CLEAR_FEATURE(ENDPOINT_HALT)
    /// and SET_INTERFACE (USB 2.0 §9.4.5), so the caller makes this call when such a request
    /// completes. A controller that keeps the toggle in hardware (an endpoint or queue head's
    /// toggle field) clears it there.
    fn reset_toggle(&mut self, address: u8, endpoint: u8);

    /// Return every endpoint of one device, both directions, to DATA0 on the host side: the
    /// device resets all of its toggles after SET_CONFIGURATION (USB 2.0 §9.4.5), and a new
    /// device given a reused address must not inherit the old one's state.
    fn reset_device_toggles(&mut self, address: u8);

    /// The interrupt/status-change entry: read the latched status, acknowledge it (the
    /// status-change path included), and report what was found.
    fn handle_interrupt(&mut self) -> InterruptEvent;
}

// --- The registry of bound controllers
// ------------------------------------------------------------

/// The bound host controllers, one per claimed PCI function. Filled by [`init`] at boot.
pub struct Registry {
    slots: SyncCell<[Option<&'static mut dyn HostController>; MAX_CONTROLLERS]>,
    /// One spin lock per slot: [`Registry::with_at`]/[`Registry::with_each`] hold the slot's lock
    /// while the controller is handed out, so two users of one controller (two mass-storage
    /// LUNs on it, say) cannot alias the `&mut`.
    locks: [SpinLock; MAX_CONTROLLERS],
}

// The slots are reached only through the cell's address: the boot binds the controllers
// single-threaded, and each slot is written once.
impl Registry {
    /// An empty registry.
    pub const fn new() -> Self {
        Registry {
            slots: SyncCell::new([None, None, None, None]),
            locks: [
                SpinLock::new(),
                SpinLock::new(),
                SpinLock::new(),
                SpinLock::new(),
            ],
        }
    }

    /// Bind one claimed controller. False when the registry is full.
    pub fn register(&self, controller: &'static mut dyn HostController) -> bool {
        // SAFETY: the boot binds the controllers single-threaded, once each; a slot is written
        // only while it is empty, so no reference to a bound controller is aliased.
        let slots = unsafe { &mut *self.slots.get() };
        let Some(slot) = slots.iter_mut().find(|slot| slot.is_none()) else {
            return false;
        };
        *slot = Some(controller);
        true
    }

    /// How many controllers are bound.
    pub fn len(&self) -> usize {
        // SAFETY: read-only walk of the slots; the boot's bind is done before this is called.
        let slots = unsafe { &*self.slots.get() };
        slots.iter().filter(|slot| slot.is_some()).count()
    }

    /// Run `f` on every bound controller, in binding order. Each controller's slot lock is held
    /// while it is handed out.
    pub fn with_each(&self, mut f: impl FnMut(&mut dyn HostController)) {
        for index in 0..MAX_CONTROLLERS {
            let _guard = self.locks[index].acquire();
            // SAFETY: the boot's bind is done; the slot's lock is held, so this call is the only
            // one handing the controller out.
            let slots = unsafe { &mut *self.slots.get() };
            if let Some(controller) = slots[index].as_mut() {
                f(&mut **controller);
            }
        }
    }

    /// Run `f` on the controller bound at `index` (its position in binding order — the slots
    /// are filled first-empty and never freed, so the registration order is the slot order).
    /// False when no controller is bound at `index`. The mass-storage slice reaches its
    /// device's controller this way, after the boot's enumeration is done.
    pub fn with_at(&self, index: usize, f: impl FnOnce(&mut dyn HostController)) -> bool {
        if index >= MAX_CONTROLLERS {
            return false;
        }
        // The slot's lock is held for the whole call, so no two calls hand the same controller
        // out at once (two LUNs on one controller serialize here).
        let _guard = self.locks[index].acquire();
        // SAFETY: the boot's bind is done before this is called, and the slot's lock is held, so
        // this call is the only one reaching the controller.
        let slots = unsafe { &mut *self.slots.get() };
        match slots.get_mut(index).and_then(|slot| slot.as_mut()) {
            Some(controller) => {
                f(&mut **controller);
                true
            }
            None => false,
        }
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

static REGISTRY: Registry = Registry::new();

/// The registry of bound host controllers, filled by [`init`] when the device tree is filled.
pub fn registry() -> &'static Registry {
    &REGISTRY
}

/// Bind the host-controller drivers to the tree's nodes, dispatching by PCI class code:
/// 0x0C0300 goes to the UHCI driver and 0x0C0330 to the xHCI driver, each claiming the node and
/// registering the controller in [`registry`]. OHCI (0x0C0310) and EHCI (0x0C0320) are documented
/// seams, reported and left unclaimed. On target only (it drives real registers, a common buffer
/// and the routed interrupt); the host tests run the drivers' register machines over simulated
/// register files instead.
#[cfg(target_arch = "x86")]
pub fn init(nodes: &crate::dev::Nodes) {
    let mut claimed = 0;
    for node in nodes.iter() {
        match node.class_code {
            uhci::CLASS_UHCI => {
                if uhci::init(node, registry()) {
                    claimed += 1;
                }
            }
            uhci::CLASS_OHCI => crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: {:02x}:{:02x}.{} class {:#08x} ohci: no driver yet",
                node.address.bus,
                node.address.dev,
                node.address.func,
                node.class_code
            ),
            CLASS_EHCI => crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: {:02x}:{:02x}.{} class {:#08x} ehci: no driver yet",
                node.address.bus,
                node.address.dev,
                node.address.func,
                node.class_code
            ),
            xhci::CLASS_XHCI => {
                if xhci::init(node, registry()) {
                    claimed += 1;
                } else {
                    crate::klog!(
                        Debug,
                        "usb",
                        sos,
                        "usb: {:02x}:{:02x}.{} class {:#08x} xhci: not claimed",
                        node.address.bus,
                        node.address.dev,
                        node.address.func,
                        node.class_code
                    );
                }
            }
            _ => {}
        }
    }
    crate::klog!(
        Debug,
        "usb",
        sos,
        "usb: {claimed} host controller(s) claimed"
    );
    // Every controller is probed and enumerated by now, so the HID devices' table is fully
    // written: start the HID poller thread here, once (the start is guarded), as the table's
    // boot-time write-once phase is over and the poller only reads it from here on.
    hid::start_poller();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake controller for the registry tests: it records the calls the seam makes on it.
    struct Fake {
        ports: u8,
        powered: [bool; 4],
    }

    impl HostController for Fake {
        fn bring_up(&mut self, _report: &mut dyn FnMut(Step)) -> bool {
            true
        }

        fn reset(&mut self) -> bool {
            true
        }

        fn port_count(&self) -> u8 {
            self.ports
        }

        fn port_status(&mut self, port: u8) -> PortStatus {
            PortStatus::from_flags(if self.powered[port as usize - 1] {
                PORT_POWER
            } else {
                0
            })
        }

        fn port_power(&mut self, port: u8, on: bool) {
            self.powered[port as usize - 1] = on;
        }

        fn port_reset(&mut self, _port: u8) -> bool {
            true
        }

        fn port_enable(&mut self, _port: u8, _on: bool) {}

        fn submit(&mut self, _urb: &Urb<'_>) -> Result<(), UrbError> {
            Err(UrbError::NotRunning)
        }

        fn poll_completion(&mut self, _in_dest: &mut [u8]) -> Option<Completion> {
            None
        }

        fn cancel(&mut self) -> Option<Completion> {
            None
        }

        fn delay_us(&mut self, _microseconds: u32) {}

        fn reset_toggle(&mut self, _address: u8, _endpoint: u8) {}

        fn reset_device_toggles(&mut self, _address: u8) {}

        fn handle_interrupt(&mut self) -> InterruptEvent {
            InterruptEvent {
                status: 0,
                changed_ports: 0,
            }
        }
    }

    /// The port status decodes the seam's flags, and keeps the controller's word apart.
    #[test]
    fn port_status_decodes_the_seam_flags() {
        let all = PORT_CURRENT_CONNECT
            | PORT_CONNECT_CHANGE
            | PORT_ENABLED
            | PORT_ENABLE_CHANGE
            | PORT_LOW_SPEED
            | PORT_RESET
            | PORT_SUSPEND
            | PORT_POWER;
        let status = PortStatus::new(all, 0x1234);
        assert!(status.connected());
        assert!(status.connect_change());
        assert!(status.enabled());
        assert!(status.enable_change());
        assert!(status.low_speed());
        assert!(status.resetting());
        assert!(status.suspended());
        assert!(status.powered());
        assert_eq!(status.flags(), all);
        assert_eq!(status.raw(), 0x1234, "the controller's own word, untouched");
        let empty = PortStatus::from_flags(0);
        assert!(!empty.connected() && !empty.enabled() && !empty.powered() && !empty.suspended());
    }

    /// The registry binds one controller per slot, up to its capacity, and hands each bound
    /// controller to `with_each` in binding order.
    #[test]
    fn the_registry_binds_one_controller_per_claimed_function() {
        let registry = Registry::new();
        assert_eq!(registry.len(), 0);
        let mut seen = std::vec::Vec::new();
        registry.with_each(|_| seen.push(0));
        assert!(seen.is_empty());

        let first: &'static mut dyn HostController = Box::leak(Box::new(Fake {
            ports: 2,
            powered: [false; 4],
        }));
        let second: &'static mut dyn HostController = Box::leak(Box::new(Fake {
            ports: 4,
            powered: [true; 4],
        }));
        assert!(registry.register(first));
        assert!(registry.register(second));
        assert_eq!(registry.len(), 2);

        let mut counts = std::vec::Vec::new();
        registry.with_each(|hc| counts.push(hc.port_count()));
        assert_eq!(counts, [2, 4], "binding order, one controller at a time");

        // The full registry refuses one more (each attempt a distinct controller).
        let mut registered = 0;
        for _ in 0..(MAX_CONTROLLERS + 1) {
            let extra: &'static mut dyn HostController = Box::leak(Box::new(Fake {
                ports: 1,
                powered: [false; 4],
            }));
            if registry.register(extra) {
                registered += 1;
            }
        }
        assert_eq!(registered, MAX_CONTROLLERS - 2);
        assert_eq!(registry.len(), MAX_CONTROLLERS);
    }

    /// [`Registry::with_at`] holds the slot's spin lock for the whole call: threads hammering
    /// one bound controller never overlap inside `f` (the in-flight count never exceeds one),
    /// and an unbound index is refused.
    #[test]
    fn with_at_serializes_each_slots_controller() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
        static MAX_SEEN: AtomicUsize = AtomicUsize::new(0);

        let registry = Registry::new();
        let controller: &'static mut dyn HostController = Box::leak(Box::new(Fake {
            ports: 2,
            powered: [false; 4],
        }));
        assert!(registry.register(controller));
        assert!(!registry.with_at(1, |_| panic!("index 1 is unbound")));

        let shared = &registry;
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..200 {
                        assert!(shared.with_at(0, |hc| {
                            let now = IN_FLIGHT.fetch_add(1, Ordering::SeqCst) + 1;
                            MAX_SEEN.fetch_max(now, Ordering::SeqCst);
                            std::thread::yield_now();
                            IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
                            assert_eq!(hc.port_count(), 2);
                        }));
                    }
                });
            }
        });
        assert_eq!(
            MAX_SEEN.load(Ordering::SeqCst),
            1,
            "no two calls held the controller at once"
        );
    }

    /// The EHCI and xHCI class codes are the documented seams, distinct from the UHCI ones.
    #[test]
    fn the_class_codes_are_the_pci_serial_bus_usb_codes() {
        assert_eq!(uhci::CLASS_UHCI, 0x0C_03_00);
        assert_eq!(uhci::CLASS_OHCI, 0x0C_03_10);
        assert_eq!(CLASS_EHCI, 0x0C_03_20);
        assert_eq!(xhci::CLASS_XHCI, 0x0C_03_30);
    }
}
