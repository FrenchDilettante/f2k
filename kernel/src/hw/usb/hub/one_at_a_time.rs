//! The bus-wide "one device at address 0" guarantee (USB 2.0 §9.1.2, §9.2.6.3), tested over a
//! fake [`HostController`] that models the whole bus: root ports, hubs and their downstream
//! ports, each device's address and its port's enable state. The fake answers a transfer from
//! every reachable device at the URB's address and records an error when more than one would
//! answer, or when a port is enabled while another device on the bus already sits at address 0,
//! or when an address is handed to a second device; it also logs the port and SET_ADDRESS
//! operations in order, so the tests pin the sequence the root-port bring-up
//! ([`super::bring_up_ports`]) and the hub discovery ([`super::discover`]) drive.

use std::format;
use std::string::String;
use std::vec::Vec;

use super::{bring_up_ports, discover, HubStep, PortPath, PortStep};
use crate::hw::usb::{
    Completion,
    CompletionStatus,
    HostController,
    InterruptEvent,
    PortStatus,
    Step,
    Transfer,
    Urb,
    UrbError,
    PORT_CURRENT_CONNECT,
    PORT_ENABLED,
    PORT_POWER,
};

/// Where a device is plugged in: a root port, or a hub's downstream port (the hub's index in
/// the bus's device list, and the port).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Where {
    Root(u8),
    Hub(usize, u8),
}

/// How a device misbehaves during its enumeration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fail {
    /// It enumerates.
    Never,
    /// It stalls the first GET_DESCRIPTOR, at address 0: no SET_ADDRESS ever goes out.
    AtDefault,
    /// It takes the SET_ADDRESS but its status stage is lost (the host sees an error).
    AtSetAddress,
    /// It takes the SET_ADDRESS, then stalls the GET_DESCRIPTOR at its new address.
    AfterAddress,
}

/// One port or SET_ADDRESS operation, named by the device on the port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Reset(&'static str),
    Enable(&'static str),
    Disable(&'static str),
    SetAddress(&'static str, u8),
}

struct Dev {
    name: &'static str,
    at: Where,
    /// Downstream port count; 0 for a function.
    hub_ports: u8,
    fail: Fail,
    address: u8,
    /// The port the device sits on is enabled.
    enabled: bool,
    /// The hub-port change bits the device's port carries (C_PORT_CONNECTION, C_PORT_RESET).
    connect_change: bool,
    reset_change: bool,
}

/// The fake bus: the devices, the operations log, the invariant breaches, and the completion
/// of the one transfer in flight.
struct Bus {
    root_ports: u8,
    devs: Vec<Dev>,
    ops: Vec<Op>,
    errors: Vec<String>,
    pending: Option<(Completion, Vec<u8>)>,
}

const HUB_PORT_CONNECTION: u16 = 1 << 0;
const HUB_PORT_ENABLE: u16 = 1 << 1;
const HUB_PORT_POWER: u16 = 1 << 8;
const HUB_C_PORT_CONNECTION: u16 = 1 << 0;
const HUB_C_PORT_RESET: u16 = 1 << 4;

impl Bus {
    fn new(root_ports: u8) -> Self {
        Self {
            root_ports,
            devs: Vec::new(),
            ops: Vec::new(),
            errors: Vec::new(),
            pending: None,
        }
    }

    fn plug(&mut self, name: &'static str, at: Where, hub_ports: u8, fail: Fail) -> usize {
        self.devs.push(Dev {
            name,
            at,
            hub_ports,
            fail,
            address: 0,
            enabled: false,
            connect_change: true,
            reset_change: false,
        });
        self.devs.len() - 1
    }

    fn at(&self, at: Where) -> Option<usize> {
        self.devs.iter().position(|dev| dev.at == at)
    }

    /// The device can see the bus: its port and every port above it are enabled.
    fn reachable(&self, index: usize) -> bool {
        let dev = &self.devs[index];
        dev.enabled
            && match dev.at {
                Where::Root(_) => true,
                Where::Hub(hub, _) => self.reachable(hub),
            }
    }

    /// The reachable devices at `address`.
    fn answering(&self, address: u8) -> Vec<usize> {
        (0..self.devs.len())
            .filter(|&i| self.reachable(i) && self.devs[i].address == address)
            .collect()
    }

    /// The bus-wide invariant: at most one reachable device sits at the default address.
    fn check_default(&mut self, after: Op) {
        let at_zero = self.answering(0);
        if at_zero.len() > 1 {
            let names: Vec<&str> = at_zero.iter().map(|&i| self.devs[i].name).collect();
            self.errors
                .push(format!("after {after:?}: {names:?} all at address 0"));
        }
    }

    /// A port reset: the device drops back to the Default state (address 0) on an enabled
    /// port.
    fn reset(&mut self, index: usize) {
        let dev = &mut self.devs[index];
        dev.address = 0;
        dev.enabled = true;
        dev.reset_change = true;
        let op = Op::Reset(dev.name);
        self.ops.push(op);
        self.check_default(op);
    }

    fn set_enabled(&mut self, index: usize, on: bool) {
        self.devs[index].enabled = on;
        let name = self.devs[index].name;
        let op = if on {
            Op::Enable(name)
        } else {
            Op::Disable(name)
        };
        self.ops.push(op);
        self.check_default(op);
    }

    /// Answer one SETUP packet on device `index`: the data stage, or how it failed.
    fn answer(&mut self, index: usize, setup: &[u8]) -> Result<Vec<u8>, CompletionStatus> {
        let w_value = u16::from(setup[2]) | (u16::from(setup[3]) << 8);
        let port = setup[4];
        let w_length = usize::from(setup[6]);
        let dev = &self.devs[index];
        let (hub_ports, fail, address, name) = (dev.hub_ports, dev.fail, dev.address, dev.name);
        let downstream = self.at(Where::Hub(index, port));
        match (setup[0], setup[1]) {
            // GET_DESCRIPTOR device / configuration.
            (0x80, 0x06) => {
                if fail == Fail::AtDefault || (fail == Fail::AfterAddress && address != 0) {
                    return Err(CompletionStatus::Stalled);
                }
                let class = if hub_ports > 0 { 0x09 } else { 0x00 };
                let mut bytes = if w_value >> 8 == 1 {
                    let id = index as u8;
                    std::vec![18, 1, 0, 2, class, 0, 0, 8, 0x34, 0x12, id, 0, 0, 0, 0, 0, 0, 1]
                } else {
                    std::vec![9, 2, 0x19, 0, 1, 1, 0, 0x80, 0x32]
                };
                bytes.truncate(w_length);
                Ok(bytes)
            }
            // SET_ADDRESS: the device takes it whatever the host sees afterwards.
            (0x00, 0x05) => {
                let to = w_value as u8;
                if self.devs.iter().any(|other| other.address == to) {
                    self.errors
                        .push(format!("address {to} given to {name} while already in use"));
                }
                self.devs[index].address = to;
                self.ops.push(Op::SetAddress(name, to));
                if fail == Fail::AtSetAddress {
                    Err(CompletionStatus::Error)
                } else {
                    Ok(Vec::new())
                }
            }
            // SET_CONFIGURATION.
            (0x00, 0x09) => Ok(Vec::new()),
            // The hub class descriptor.
            (0xA0, 0x06) => Ok(std::vec![9, 0x29, hub_ports, 0, 0, 0, 0, 0]),
            // GET_STATUS on a downstream port.
            (0xA3, 0x00) => {
                let (status, change) = match downstream {
                    None => (HUB_PORT_POWER, 0),
                    Some(d) => {
                        let dev = &self.devs[d];
                        let mut status = HUB_PORT_POWER | HUB_PORT_CONNECTION;
                        if dev.enabled {
                            status |= HUB_PORT_ENABLE;
                        }
                        let mut change = 0;
                        if dev.connect_change {
                            change |= HUB_C_PORT_CONNECTION;
                        }
                        if dev.reset_change {
                            change |= HUB_C_PORT_RESET;
                        }
                        (status, change)
                    }
                };
                Ok(std::vec![
                    status as u8,
                    (status >> 8) as u8,
                    change as u8,
                    (change >> 8) as u8
                ])
            }
            // SET_FEATURE on a downstream port: PORT_RESET resets and enables it.
            (0x23, 0x03) => {
                if let (4, Some(d)) = (w_value, downstream) {
                    self.reset(d);
                }
                Ok(Vec::new())
            }
            // CLEAR_FEATURE on a downstream port: PORT_ENABLE, or a change bit.
            (0x23, 0x01) => {
                if let Some(d) = downstream {
                    match w_value {
                        1 => self.set_enabled(d, false),
                        16 => self.devs[d].connect_change = false,
                        20 => self.devs[d].reset_change = false,
                        _ => {}
                    }
                }
                Ok(Vec::new())
            }
            _ => Err(CompletionStatus::Stalled),
        }
    }
}

impl HostController for Bus {
    fn bring_up(&mut self, _report: &mut dyn FnMut(Step)) -> bool {
        true
    }

    fn reset(&mut self) -> bool {
        true
    }

    fn port_count(&self) -> u8 {
        self.root_ports
    }

    fn port_status(&mut self, port: u8) -> PortStatus {
        let mut raw = PORT_POWER;
        if let Some(d) = self.at(Where::Root(port)) {
            raw |= PORT_CURRENT_CONNECT;
            if self.devs[d].enabled {
                raw |= PORT_ENABLED;
            }
        }
        PortStatus::from_flags(raw)
    }

    fn port_power(&mut self, _port: u8, _on: bool) {}

    fn port_reset(&mut self, port: u8) -> bool {
        // The seam's reset leaves a connected port enabled (the UHCI driver sets Port Enabled
        // as part of it); the bring-up enables it again right after, which changes nothing.
        if let Some(d) = self.at(Where::Root(port)) {
            self.reset(d);
        }
        true
    }

    fn port_enable(&mut self, port: u8, on: bool) {
        if let Some(d) = self.at(Where::Root(port)) {
            self.set_enabled(d, on);
        }
    }

    fn submit(&mut self, urb: &Urb<'_>) -> Result<(), UrbError> {
        let buffer: &[u8] = match &urb.transfer {
            Transfer::In(buffer) => buffer,
            Transfer::Out(buffer) => buffer,
        };
        let answering = self.answering(urb.address);
        let result = match answering[..] {
            [] => Err(CompletionStatus::Error),
            [index] => self.answer(index, &buffer[..8]),
            _ => {
                self.errors.push(format!(
                    "{} devices answered at address {}",
                    answering.len(),
                    urb.address
                ));
                Err(CompletionStatus::Error)
            }
        };
        let (status, data) = match result {
            Ok(data) => (CompletionStatus::Completed, data),
            Err(status) => (status, Vec::new()),
        };
        let completion = Completion {
            address: urb.address,
            endpoint: urb.endpoint,
            status,
            transferred: data.len() as u32,
        };
        self.pending = Some((completion, data));
        Ok(())
    }

    fn poll_completion(&mut self, in_dest: &mut [u8]) -> Option<Completion> {
        let (completion, data) = self.pending.take()?;
        in_dest[..data.len()].copy_from_slice(&data);
        Some(completion)
    }

    fn cancel(&mut self) -> Option<Completion> {
        self.pending.take().map(|(completion, _)| Completion {
            status: CompletionStatus::Cancelled,
            ..completion
        })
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

/// Run the root-port bring-up over `bus` with the discovery on every port, the first address
/// handed out being `first`: the port steps, the hub steps and the next free address.
fn run(bus: &mut Bus, first: u8) -> (Vec<PortStep>, Vec<HubStep>, u8) {
    let mut next_address = first;
    let mut port_steps = Vec::new();
    let mut hub_steps = Vec::new();
    let mut enumerate = |bus: &mut Bus, port: u8| {
        discover(
            bus,
            PortPath::root(port),
            &mut next_address,
            &mut |_, _| {},
            &mut |step| hub_steps.push(step),
            &mut |_, _, _| {},
            &mut |_| {},
        )
        .is_some()
    };
    bring_up_ports(bus, &mut |step| port_steps.push(step), &mut enumerate);
    (port_steps, hub_steps, next_address)
}

/// Two devices on two root ports: the second port is not reset or enabled until the first
/// device has left address 0, so the two never answer together.
#[test]
fn root_ports_are_enumerated_one_after_the_other() {
    let mut bus = Bus::new(2);
    bus.plug("a", Where::Root(1), 0, Fail::Never);
    bus.plug("b", Where::Root(2), 0, Fail::Never);
    let (port_steps, _, next) = run(&mut bus, 1);

    assert_eq!(bus.errors, Vec::<String>::new());
    assert_eq!(
        bus.ops,
        [
            Op::Reset("a"),
            Op::Enable("a"),
            Op::SetAddress("a", 1),
            Op::Reset("b"),
            Op::Enable("b"),
            Op::SetAddress("b", 2),
        ]
    );
    assert_eq!(next, 3);
    assert!(!port_steps
        .iter()
        .any(|step| matches!(step, PortStep::Disabled { .. })));
}

/// A device that fails before SET_ADDRESS has its root port disabled before the next port is
/// reset, and its address is not used up: the next device gets it.
#[test]
fn a_root_device_failing_at_address_0_is_disabled_before_the_next_port() {
    let mut bus = Bus::new(2);
    bus.plug("dead", Where::Root(1), 0, Fail::AtDefault);
    bus.plug("b", Where::Root(2), 0, Fail::Never);
    let (port_steps, _, next) = run(&mut bus, 1);

    assert_eq!(bus.errors, Vec::<String>::new());
    assert_eq!(
        bus.ops,
        [
            Op::Reset("dead"),
            Op::Enable("dead"),
            Op::Disable("dead"),
            Op::Reset("b"),
            Op::Enable("b"),
            Op::SetAddress("b", 1),
        ]
    );
    assert_eq!(next, 2);
    assert!(port_steps.contains(&PortStep::Disabled { port: 1 }));
    assert!(!port_steps.contains(&PortStep::Disabled { port: 2 }));
}

/// A device that may have taken its address (SET_ADDRESS sent, then a lost status stage or a
/// later step failing) keeps that address to itself: its port is disabled and the next device
/// is given the following address.
#[test]
fn a_root_device_failing_after_set_address_does_not_lend_its_address() {
    for fail in [Fail::AtSetAddress, Fail::AfterAddress] {
        let mut bus = Bus::new(2);
        bus.plug("half", Where::Root(1), 0, fail);
        bus.plug("b", Where::Root(2), 0, Fail::Never);
        let (port_steps, _, next) = run(&mut bus, 1);

        assert_eq!(bus.errors, Vec::<String>::new(), "{fail:?}");
        assert_eq!(
            bus.ops,
            [
                Op::Reset("half"),
                Op::Enable("half"),
                Op::SetAddress("half", 1),
                Op::Disable("half"),
                Op::Reset("b"),
                Op::Enable("b"),
                Op::SetAddress("b", 2),
            ],
            "{fail:?}"
        );
        assert_eq!(next, 3, "{fail:?}");
        assert!(port_steps.contains(&PortStep::Disabled { port: 1 }));
    }
}

/// A hub's downstream ports are reset one at a time, each device addressed before the next
/// port is reset; the empty ports are never reset; the next root port waits for the whole tree
/// below the first.
#[test]
fn hub_ports_are_enumerated_one_after_the_other() {
    let mut bus = Bus::new(2);
    let hub = bus.plug("hub", Where::Root(1), 4, Fail::Never);
    bus.plug("c", Where::Hub(hub, 1), 0, Fail::Never);
    bus.plug("d", Where::Hub(hub, 3), 0, Fail::Never);
    bus.plug("e", Where::Root(2), 0, Fail::Never);
    let (_, hub_steps, next) = run(&mut bus, 1);

    assert_eq!(bus.errors, Vec::<String>::new());
    assert_eq!(
        bus.ops,
        [
            Op::Reset("hub"),
            Op::Enable("hub"),
            Op::SetAddress("hub", 1),
            Op::Reset("c"),
            Op::SetAddress("c", 2),
            Op::Reset("d"),
            Op::SetAddress("d", 3),
            Op::Reset("e"),
            Op::Enable("e"),
            Op::SetAddress("e", 4),
        ]
    );
    assert_eq!(next, 5);
    // Port 1's device is found (and enumerated) before port 2 is even read.
    let found_1 = hub_steps
        .iter()
        .position(|step| matches!(step, HubStep::DownstreamDevice { port: 1, .. }))
        .unwrap();
    let status_2 = hub_steps
        .iter()
        .position(|step| matches!(step, HubStep::PortStatus { port: 2, .. }))
        .unwrap();
    assert!(found_1 < status_2);
}

/// A device behind a hub that fails after its SET_ADDRESS gets its hub port disabled
/// (CLEAR_FEATURE PORT_ENABLE) before the next hub port is reset, and keeps its address.
#[test]
fn a_hub_device_failing_after_set_address_is_disabled_and_keeps_its_address() {
    let mut bus = Bus::new(1);
    let hub = bus.plug("hub", Where::Root(1), 2, Fail::Never);
    bus.plug("half", Where::Hub(hub, 1), 0, Fail::AfterAddress);
    bus.plug("d", Where::Hub(hub, 2), 0, Fail::Never);
    let (_, hub_steps, next) = run(&mut bus, 1);

    assert_eq!(bus.errors, Vec::<String>::new());
    assert_eq!(
        bus.ops,
        [
            Op::Reset("hub"),
            Op::Enable("hub"),
            Op::SetAddress("hub", 1),
            Op::Reset("half"),
            Op::SetAddress("half", 2),
            Op::Disable("half"),
            Op::Reset("d"),
            Op::SetAddress("d", 3),
        ]
    );
    assert_eq!(next, 4);
    assert!(hub_steps
        .iter()
        .any(|step| matches!(step, HubStep::PortDisabled { port: 1, .. })));
    // The hub itself enumerated: its root port stays enabled.
    assert!(bus.devs[hub].enabled);
}

/// A device failing at address 0 behind a hub is disabled before the next hub port is reset.
#[test]
fn a_hub_device_failing_at_address_0_is_disabled_before_the_next_port() {
    let mut bus = Bus::new(1);
    let hub = bus.plug("hub", Where::Root(1), 2, Fail::Never);
    bus.plug("dead", Where::Hub(hub, 1), 0, Fail::AtDefault);
    bus.plug("d", Where::Hub(hub, 2), 0, Fail::Never);
    run(&mut bus, 1);

    assert_eq!(bus.errors, Vec::<String>::new());
    assert_eq!(
        bus.ops,
        [
            Op::Reset("hub"),
            Op::Enable("hub"),
            Op::SetAddress("hub", 1),
            Op::Reset("dead"),
            Op::Disable("dead"),
            Op::Reset("d"),
            Op::SetAddress("d", 2),
        ]
    );
}

/// A hub behind a hub: the whole tree below the inner hub is addressed before the outer hub's
/// next port is reset.
#[test]
fn the_guarantee_holds_across_nested_hubs() {
    let mut bus = Bus::new(1);
    let outer = bus.plug("outer", Where::Root(1), 2, Fail::Never);
    let inner = bus.plug("inner", Where::Hub(outer, 1), 2, Fail::Never);
    bus.plug("f", Where::Hub(inner, 1), 0, Fail::Never);
    bus.plug("g", Where::Hub(inner, 2), 0, Fail::Never);
    bus.plug("h", Where::Hub(outer, 2), 0, Fail::Never);
    let (_, _, next) = run(&mut bus, 1);

    assert_eq!(bus.errors, Vec::<String>::new());
    assert_eq!(
        bus.ops,
        [
            Op::Reset("outer"),
            Op::Enable("outer"),
            Op::SetAddress("outer", 1),
            Op::Reset("inner"),
            Op::SetAddress("inner", 2),
            Op::Reset("f"),
            Op::SetAddress("f", 3),
            Op::Reset("g"),
            Op::SetAddress("g", 4),
            Op::Reset("h"),
            Op::SetAddress("h", 5),
        ]
    );
    assert_eq!(next, 6);
}

/// Past address 127 no device is addressed: the device is reported, left at address 0 and its
/// port disabled, so it cannot collide with anything enumerated later.
#[test]
fn a_device_past_the_last_address_is_disabled() {
    let mut bus = Bus::new(2);
    bus.plug("a", Where::Root(1), 0, Fail::Never);
    bus.plug("b", Where::Root(2), 0, Fail::Never);
    let (port_steps, hub_steps, next) = run(&mut bus, 127);

    assert_eq!(bus.errors, Vec::<String>::new());
    assert_eq!(
        bus.ops,
        [
            Op::Reset("a"),
            Op::Enable("a"),
            Op::SetAddress("a", 127),
            Op::Reset("b"),
            Op::Enable("b"),
            Op::Disable("b"),
        ]
    );
    assert_eq!(next, 128);
    assert!(hub_steps.iter().any(|step| matches!(
        step,
        HubStep::Failed {
            at: "no free device addresses",
            ..
        }
    )));
    assert!(port_steps.contains(&PortStep::Disabled { port: 2 }));
}

/// The fake itself catches the bug the sequencing fixes: two enabled devices at address 0 (the
/// old "reset every port first" order) are reported, and so is a reused address.
#[test]
fn the_fake_bus_reports_two_devices_at_address_0_and_a_reused_address() {
    let mut bus = Bus::new(2);
    bus.plug("a", Where::Root(1), 0, Fail::Never);
    bus.plug("b", Where::Root(2), 0, Fail::Never);
    // The old order: both ports reset and enabled before any enumeration.
    for port in 1..=2 {
        bus.port_reset(port);
        bus.port_enable(port, true);
    }
    // Flagged at port 2's reset, and again at its enable.
    assert_eq!(bus.errors.len(), 2, "{:?}", bus.errors);
    // A transfer to address 0 now has two answers.
    let mut buffer = [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x08, 0x00];
    let urb = Urb {
        address: 0,
        endpoint: 0x80,
        transfer: Transfer::In(&mut buffer),
    };
    bus.submit(&urb).unwrap();
    assert_eq!(bus.errors.len(), 3, "{:?}", bus.errors);

    // A reused address: the first device keeps 1 on a disabled port, the second is given 1.
    let mut bus = Bus::new(2);
    let a = bus.plug("a", Where::Root(1), 0, Fail::Never);
    let b = bus.plug("b", Where::Root(2), 0, Fail::Never);
    bus.devs[a].address = 1;
    bus.devs[b].enabled = true;
    let buffer = [0x00, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00];
    let urb = Urb {
        address: 0,
        endpoint: 0x00,
        transfer: Transfer::Out(&buffer),
    };
    bus.submit(&urb).unwrap();
    assert_eq!(bus.errors.len(), 1, "{:?}", bus.errors);
}
