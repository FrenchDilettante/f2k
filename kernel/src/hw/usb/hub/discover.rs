//! The external hub's downstream port bring-up and the recursive discovery below a root-hub
//! port ([`discover`]): a hub's ports are powered all at once ([`power_hub_ports`]), then one
//! port at a time ([`bring_up_hub_port`]) its status is read and its change bits acknowledged
//! (the status-change path, polled through GET_PORT_STATUS — the hub's interrupt-IN endpoint is
//! a later slice, the seam runs control transfers only), a connected port is reset and enabled,
//! and the device on it is enumerated (and, when it is a hub, the tree below it) before the
//! next port is reset: only one device on the bus is ever at the default address 0 (USB 2.0
//! §9.1.2, §9.2.6.3).

use super::super::r#enum::{self, DeviceInfo, EnumStep};
use super::super::HostController;
use super::class::{
    HubInfo,
    HubIo,
    HubStep,
    PortPath,
    FEAT_PORT_ENABLE,
    FEAT_PORT_POWER,
    FEAT_PORT_RESET,
    HUB_C_PORT_ENABLE,
    HUB_C_PORT_RESET,
    HUB_DEVICE_CLASS,
    MAX_HUB_DEPTH,
};

/// How many times a downstream port's reset is polled (each poll a GET_PORT_STATUS control
/// transfer) before giving up: a real hub's reset takes about 10 ms, a few polls' worth.
const HUB_RESET_POLLS: u32 = 100;

/// Power an external hub's downstream ports on (setting each port covers ganged and per-port
/// power alike). Powering resets nothing: the devices stay in the Powered state, off the bus's
/// address 0, until their port is reset. False when the hub sits too deep for its ports to get
/// a path (reported), so none of them is brought up.
pub fn power_hub_ports<HC: HostController + ?Sized>(io: &mut HubIo<'_, HC>, hub: &HubInfo) -> bool {
    let path = io.path;
    if path.len() as usize >= MAX_HUB_DEPTH {
        (io.report)(HubStep::Failed {
            path,
            at: "hub too deep",
        });
        return false;
    }
    for port in 1..=hub.ports {
        let port_path = path.child(port).expect("the depth cap was checked above");
        if io.set_port_feature(port, FEAT_PORT_POWER, "set port power") {
            (io.report)(HubStep::PortPower {
                path: port_path,
                port,
            });
        }
    }
    true
}

/// What one downstream port's bring-up left behind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubPortUp {
    /// No reset went out (nothing connected, over-current, the status read or the reset
    /// request failed): the port has no device at address 0.
    Untouched,
    /// The port was reset; `enabled` says whether it came up enabled. A reset port that is not
    /// enabled may still finish its reset later, so the caller disables it.
    Reset { enabled: bool },
}

/// Bring up one external-hub downstream port (powered by [`power_hub_ports`]): read its status,
/// report and clear its change bits, reset a connected port (SET_FEATURE PORT_RESET, polled
/// until the hub reports the reset done, then C_PORT_RESET cleared), and report the enabled
/// result. An over-current port is reported and left alone. The caller enumerates the device
/// on an enabled port before bringing up the next one.
pub fn bring_up_hub_port<HC: HostController + ?Sized>(
    io: &mut HubIo<'_, HC>,
    port: u8,
) -> HubPortUp {
    let Some(port_path) = io.path.child(port) else {
        return HubPortUp::Untouched;
    };
    let Some(status) = io.port_status(port) else {
        return HubPortUp::Untouched;
    };
    (io.report)(HubStep::PortStatus {
        path: port_path,
        port,
        status: status.status(),
        change: status.change(),
    });
    if status.change() != 0 {
        (io.report)(HubStep::PortChange {
            path: port_path,
            port,
            change: status.change(),
        });
        io.clear_port_changes(port, status.change());
    }
    if !status.connected() {
        return HubPortUp::Untouched;
    }
    (io.report)(HubStep::PortConnected {
        path: port_path,
        port,
    });
    if status.over_current() {
        (io.report)(HubStep::PortOverCurrent {
            path: port_path,
            port,
        });
        return HubPortUp::Untouched;
    }
    // Reset the port, then poll until the hub reports the reset done (PORT_RESET clear,
    // C_PORT_RESET latched). A SET_FEATURE the hub did not acknowledge is reported as failed by
    // the request itself; no reset went out then, and the poll loop is skipped.
    if !io.set_port_feature(port, FEAT_PORT_RESET, "set port reset") {
        (io.report)(HubStep::PortReset {
            path: port_path,
            port,
            completed: false,
        });
        return HubPortUp::Untouched;
    }
    let mut completed = false;
    for _ in 0..HUB_RESET_POLLS {
        let Some(poll) = io.port_status(port) else {
            break;
        };
        if !poll.resetting() && poll.reset_change() {
            completed = true;
            break;
        }
    }
    (io.report)(HubStep::PortReset {
        path: port_path,
        port,
        completed,
    });
    if !completed {
        return HubPortUp::Reset { enabled: false };
    }
    // Acknowledge the reset (and enable) change, then read the port back.
    io.clear_port_changes(port, HUB_C_PORT_RESET | HUB_C_PORT_ENABLE);
    let enabled = io.port_status(port).is_some_and(|status| status.enabled());
    (io.report)(HubStep::PortEnabled {
        path: port_path,
        port,
        enabled,
    });
    HubPortUp::Reset { enabled }
}

/// Disable one downstream port (CLEAR_FEATURE PORT_ENABLE), so the device on it stops
/// answering — at address 0 or at a half-assigned address — before the next port is reset.
fn disable_hub_port<HC: HostController + ?Sized>(io: &mut HubIo<'_, HC>, port: u8) {
    if io.clear_port_feature(port, FEAT_PORT_ENABLE) {
        if let Some(path) = io.path.child(port) {
            (io.report)(HubStep::PortDisabled { path, port });
        }
    } else {
        let path = io.path;
        (io.report)(HubStep::Failed {
            path,
            at: "clear port enable",
        });
    }
}

/// Discover the device tree below one root-hub port: enumerate the device on `path`
/// (GET_DESCRIPTOR/SET_ADDRESS/SET_CONFIGURATION through [`r#enum::enumerate_device`], each
/// step reported through `enum_report` with its path); every enumerated device is reported to
/// `on_device` (the mass-storage slice claims the MSC ones there); when it is a hub
/// ([`HUB_DEVICE_CLASS`]), read its hub class descriptor, power its downstream ports
/// ([`power_hub_ports`]), then one port at a time bring the port up ([`bring_up_hub_port`]) and
/// recurse into it before the next port is reset; a port whose device did not enumerate (or
/// whose reset never completed) is disabled. Device addresses come from `next_address`
/// (1..=127): an address is used up once a SET_ADDRESS carrying it went out, whether or not the
/// rest of that device's enumeration succeeded. The device on `path`, or None when its
/// enumeration failed — the caller then disables the port `path` ends at.
pub fn discover<HC: HostController + ?Sized>(
    controller: &mut HC,
    path: PortPath,
    next_address: &mut u8,
    enum_report: &mut dyn FnMut(PortPath, EnumStep),
    hub_report: &mut dyn FnMut(HubStep),
    on_device: &mut dyn FnMut(&mut HC, &DeviceInfo, PortPath),
    pump: &mut dyn FnMut(&mut HC),
) -> Option<DeviceInfo> {
    /// USB device addresses run 1..=127 (0 is the default before SET_ADDRESS).
    const MAX_ADDRESS: u8 = 127;
    if *next_address > MAX_ADDRESS {
        hub_report(HubStep::Failed {
            path,
            at: "no free device addresses",
        });
        return None;
    }
    let address = *next_address;
    let mut enum_map = |step: EnumStep| enum_report(path, step);
    let info = match r#enum::enumerate_device(controller, path.port(), address, &mut enum_map, pump)
    {
        Ok(info) => info,
        Err(failed) => {
            // The device may hold the address: never hand it to another one.
            if failed.address_sent {
                *next_address += 1;
            }
            return None;
        }
    };
    *next_address += 1;
    on_device(controller, &info, path);
    if info.class != HUB_DEVICE_CLASS {
        return Some(info);
    }
    // A hub: its hub class descriptor, then its downstream ports, one at a time, each device
    // found enumerated (recursively — a hub behind a hub works the same way) before the next
    // port is reset.
    let mut io = HubIo {
        controller,
        path,
        address,
        report: hub_report,
        pump,
    };
    let Some(hub) = io.descriptor() else {
        return Some(info);
    };
    if !power_hub_ports(&mut io, &hub) {
        return Some(info);
    }
    for port in 1..=hub.ports {
        let enabled = match bring_up_hub_port(&mut io, port) {
            HubPortUp::Untouched => continue,
            HubPortUp::Reset { enabled } => enabled,
        };
        let port_path = path.child(port).expect("power_hub_ports checked the depth");
        let found = enabled && {
            (io.report)(HubStep::DownstreamDevice {
                path: port_path,
                port,
            });
            // The downstream device's own result is reported through the same callbacks; the
            // return of this level is the hub itself.
            discover(
                &mut *io.controller,
                port_path,
                next_address,
                &mut *enum_report,
                &mut *io.report,
                &mut *on_device,
                &mut *io.pump,
            )
            .is_some()
        };
        if !found {
            disable_hub_port(&mut io, port);
        }
    }
    Some(info)
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::super::bring_up_ports;
    use super::super::class::{
        HUB_C_PORT_CONNECTION,
        HUB_C_PORT_OVER_CURRENT,
        HUB_PORT_CONNECTION,
        HUB_PORT_POWER,
        MAX_TRACKED_PORTS,
    };
    use super::*;
    use crate::hal::Io;
    // --- The external hub over the simulated controller
    // -------------------------------------------
    use crate::hw::usb::r#enum::{Descriptor, DeviceInfo, EnumStep};
    use crate::hw::usb::uhci::port::{PORTSC_CCS, PORTSC_CSC};
    use crate::hw::usb::uhci::sim::Sim;
    use crate::hw::usb::uhci::td::Td;
    use crate::hw::usb::uhci::Uhci;
    use crate::hw::usb::uhci::{DATA_BYTES, ENTRY_TERMINATE, FRAME_LIST_ENTRIES, TD_SLOTS};

    const TDS_BUS: u32 = 0x0050_1000;
    const DATA_BUS: u32 = 0x0050_2000;

    /// The external hub's 8-byte device descriptor prefix (bDeviceClass 0x09 at byte 4).
    const HUB_DEV_8: [u8; 8] = [0x12, 0x01, 0x00, 0x01, 0x09, 0x00, 0x00, 0x08];
    /// The hub's full 18-byte device descriptor: class 0x09, vendor 0x1d6b, product 0x0002.
    const HUB_DEV_18: [u8; 18] = [
        0x12, 0x01, 0x00, 0x01, 0x09, 0x00, 0x00, 0x08, 0x6B, 0x1D, 0x02, 0x00, 0x02, 0x03, 0x01,
        0x02, 0x00, 0x01,
    ];
    /// The hub's 9-byte configuration descriptor header: 0x19 bytes total, one interface.
    const HUB_CONFIG_9: [u8; 9] = [0x09, 0x02, 0x19, 0x00, 0x01, 0x01, 0x00, 0xE0, 0x00];
    /// The keyboard behind the hub: 8-byte prefix, 18-byte descriptor (class 0), config header.
    const KBD_DEV_8: [u8; 8] = [0x12, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x08];
    const KBD_DEV_18: [u8; 18] = [
        0x12, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x08, 0x6B, 0x1D, 0x01, 0x01, 0x00, 0x01, 0x01,
        0x02, 0x00, 0x01,
    ];
    const KBD_CONFIG_9: [u8; 9] = [0x09, 0x02, 0x22, 0x00, 0x01, 0x01, 0x00, 0xA0, 0x32];

    /// Build a UHCI register machine over a fresh simulated register file with the schedule
    /// attached, a simulated external hub on root port 1 (its downstream port 1 carrying the
    /// keyboard), and the device responses queued in the order the enumeration consumes them
    /// (the hub's three, then the keyboard's three). The schedule's arrays are leaked so the
    /// Sim's raw views of them stay valid.
    fn hub_rig() -> (
        Sim,
        &'static mut [u32; FRAME_LIST_ENTRIES],
        &'static mut [Td; TD_SLOTS],
        &'static mut [u8; DATA_BYTES],
    ) {
        let mut sim = Sim::new(0xC000);
        sim.set_portsc(1, PORTSC_CCS | PORTSC_CSC);
        sim.set_portsc(2, 0);
        sim.attach_hub(4);
        sim.hub_set_connected(1, true);
        let entries: &'static mut [u32; FRAME_LIST_ENTRIES] =
            Box::leak(Box::new([ENTRY_TERMINATE; FRAME_LIST_ENTRIES]));
        let tds: &'static mut [Td; TD_SLOTS] = Box::leak(Box::new([Td::default(); TD_SLOTS]));
        let data: &'static mut [u8; DATA_BYTES] = Box::leak(Box::new([0u8; DATA_BYTES]));
        sim.attach_schedule(entries, tds, TDS_BUS);
        sim.attach_data(data, DATA_BUS);
        sim.queue_response(&HUB_DEV_8);
        sim.queue_response(&HUB_DEV_18);
        sim.queue_response(&HUB_CONFIG_9);
        sim.queue_response(&KBD_DEV_8);
        sim.queue_response(&KBD_DEV_18);
        sim.queue_response(&KBD_CONFIG_9);
        (sim, entries, tds, data)
    }

    /// The pump between completion polls: record the staged SETUP packet (deduped) and run the
    /// simulated controller's frame, as the enum tests do.
    fn recording_pump<'a>(
        setups: &'a mut Vec<[u8; 8]>,
    ) -> impl FnMut(&mut Uhci<'_, &mut Sim>) + 'a {
        move |hc| {
            let setup: [u8; 8] = hc.io_mut().staged(0, 8).try_into().unwrap();
            if setups.last() != Some(&setup) {
                setups.push(setup);
            }
            hc.io_mut().run_frame();
        }
    }

    /// Run [`discover`] over a fresh hub rig (the schedule attached, the root ports brought
    /// up), with `script` applied to the Sim first: the discover's result, the hub steps, the
    /// staged SETUP packets and the next free address.
    fn run_discover(
        script: impl FnOnce(&mut Sim),
    ) -> (Option<DeviceInfo>, Vec<HubStep>, Vec<[u8; 8]>, u8) {
        let (mut sim, mut entries, mut tds, mut data) = hub_rig();
        script(&mut sim);
        let mut uhci = Uhci::with_schedule(
            &mut sim,
            0xC000,
            0x0050_0000,
            entries,
            TDS_BUS,
            tds,
            DATA_BUS,
            data,
        );
        bring_up_ports(&mut uhci, &mut |_| {}, &mut |_, _| true);

        let mut hub_steps: Vec<HubStep> = Vec::new();
        let mut setups: Vec<[u8; 8]> = Vec::new();
        let mut next_address = 1u8;
        let info = discover(
            &mut uhci,
            PortPath::root(1),
            &mut next_address,
            &mut |_, _| {},
            &mut |step| hub_steps.push(step),
            &mut |_, _, _| {},
            &mut recording_pump(&mut setups),
        );
        (info, hub_steps, setups, next_address)
    }

    /// A device behind an external hub is found and enumerated: the hub on root port 1
    /// enumerates (class 0x09), its hub class descriptor is read (4 downstream ports), the
    /// ports are powered, port 1 reports its connect change, is reset (two status polls: the
    /// reset completes on the second) and enabled, and the keyboard on port 1 is enumerated
    /// at the next address — every step reported with its port path, every hub-class request
    /// pinned byte for byte.
    #[test]
    fn a_device_behind_an_external_hub_is_enumerated_through_the_hub() {
        let (mut sim, mut entries, mut tds, mut data) = hub_rig();
        let mut uhci = Uhci::with_schedule(
            &mut sim,
            0xC000,
            0x0050_0000,
            entries,
            TDS_BUS,
            tds,
            DATA_BUS,
            data,
        );
        let up = bring_up_ports(&mut uhci, &mut |_| {}, &mut |_, _| true);
        assert_eq!(up.connected, 1);

        let mut hub_steps: Vec<HubStep> = Vec::new();
        let mut enum_steps: Vec<(PortPath, EnumStep)> = Vec::new();
        let mut setups: Vec<[u8; 8]> = Vec::new();
        let mut next_address = 1u8;
        let info = discover(
            &mut uhci,
            PortPath::root(1),
            &mut next_address,
            &mut |path, step| enum_steps.push((path, step)),
            &mut |step| hub_steps.push(step),
            &mut |_, _, _| {},
            &mut recording_pump(&mut setups),
        )
        .expect("the hub and the keyboard behind it both enumerate");

        // The hub itself is the discover's return; the keyboard took the next address.
        assert_eq!(
            info,
            DeviceInfo {
                port: 1,
                address: 1,
                class: HUB_DEVICE_CLASS,
                max_packet0: 0x08,
                vendor: 0x1D6B,
                product: 0x0002,
                configurations: 1,
                config_value: 1,
                config_total_len: 0x19,
            }
        );
        assert_eq!(next_address, 3, "the hub took 1, the keyboard 2");

        // The hub steps, in order: descriptor, power on all four ports, then port 1's status
        // (connect change latched), change, connect, reset done, enabled, the downstream device
        // found on port 1 (enumerated before any other port is looked at), then the empty ports
        // 2-4 read back.
        let root = PortPath::root(1);
        assert_eq!(
            hub_steps,
            [
                HubStep::HubDescriptor {
                    path: root,
                    address: 1,
                    ports: 4,
                    characteristics: 0
                },
                HubStep::PortPower {
                    path: root.child(1).unwrap(),
                    port: 1
                },
                HubStep::PortPower {
                    path: root.child(2).unwrap(),
                    port: 2
                },
                HubStep::PortPower {
                    path: root.child(3).unwrap(),
                    port: 3
                },
                HubStep::PortPower {
                    path: root.child(4).unwrap(),
                    port: 4
                },
                HubStep::PortStatus {
                    path: root.child(1).unwrap(),
                    port: 1,
                    status: HUB_PORT_CONNECTION | HUB_PORT_POWER,
                    change: HUB_C_PORT_CONNECTION
                },
                HubStep::PortChange {
                    path: root.child(1).unwrap(),
                    port: 1,
                    change: HUB_C_PORT_CONNECTION
                },
                HubStep::PortConnected {
                    path: root.child(1).unwrap(),
                    port: 1
                },
                HubStep::PortReset {
                    path: root.child(1).unwrap(),
                    port: 1,
                    completed: true
                },
                HubStep::PortEnabled {
                    path: root.child(1).unwrap(),
                    port: 1,
                    enabled: true
                },
                HubStep::DownstreamDevice {
                    path: root.child(1).unwrap(),
                    port: 1
                },
                HubStep::PortStatus {
                    path: root.child(2).unwrap(),
                    port: 2,
                    status: HUB_PORT_POWER,
                    change: 0
                },
                HubStep::PortStatus {
                    path: root.child(3).unwrap(),
                    port: 3,
                    status: HUB_PORT_POWER,
                    change: 0
                },
                HubStep::PortStatus {
                    path: root.child(4).unwrap(),
                    port: 4,
                    status: HUB_PORT_POWER,
                    change: 0
                },
            ]
        );

        // The enumeration steps: the hub at path 1 (address 1), then the keyboard at path
        // 1.1 (address 2), each the full GET_DESCRIPTOR/SET_ADDRESS/SET_CONFIGURATION sequence.
        let hub_path = PortPath::root(1);
        let kbd_path = hub_path.child(1).unwrap();
        assert_eq!(
            enum_steps,
            [
                (
                    hub_path,
                    EnumStep::GetDescriptor {
                        address: 0,
                        desc: Descriptor::Device,
                        requested: 8,
                        received: 8
                    }
                ),
                (hub_path, EnumStep::SetAddress { from: 0, to: 1 }),
                (
                    hub_path,
                    EnumStep::GetDescriptor {
                        address: 1,
                        desc: Descriptor::Device,
                        requested: 18,
                        received: 18
                    }
                ),
                (
                    hub_path,
                    EnumStep::Device {
                        address: 1,
                        class: 0x09,
                        max_packet: 0x08,
                        vendor: 0x1D6B,
                        product: 0x0002,
                        configurations: 1
                    }
                ),
                (
                    hub_path,
                    EnumStep::GetDescriptor {
                        address: 1,
                        desc: Descriptor::Config,
                        requested: 9,
                        received: 9
                    }
                ),
                (
                    hub_path,
                    EnumStep::Config {
                        address: 1,
                        total_len: 0x19,
                        interfaces: 1,
                        value: 1
                    }
                ),
                (
                    hub_path,
                    EnumStep::SetConfiguration {
                        address: 1,
                        value: 1
                    }
                ),
                (
                    kbd_path,
                    EnumStep::GetDescriptor {
                        address: 0,
                        desc: Descriptor::Device,
                        requested: 8,
                        received: 8
                    }
                ),
                (kbd_path, EnumStep::SetAddress { from: 0, to: 2 }),
                (
                    kbd_path,
                    EnumStep::GetDescriptor {
                        address: 2,
                        desc: Descriptor::Device,
                        requested: 18,
                        received: 18
                    }
                ),
                (
                    kbd_path,
                    EnumStep::Device {
                        address: 2,
                        class: 0x00,
                        max_packet: 0x08,
                        vendor: 0x1D6B,
                        product: 0x0101,
                        configurations: 1
                    }
                ),
                (
                    kbd_path,
                    EnumStep::GetDescriptor {
                        address: 2,
                        desc: Descriptor::Config,
                        requested: 9,
                        received: 9
                    }
                ),
                (
                    kbd_path,
                    EnumStep::Config {
                        address: 2,
                        total_len: 0x22,
                        interfaces: 1,
                        value: 1
                    }
                ),
                (
                    kbd_path,
                    EnumStep::SetConfiguration {
                        address: 2,
                        value: 1
                    }
                ),
            ]
        );

        // The hub-class requests (bmRequestType type bits = class), byte for byte: the hub
        // descriptor, the four power-ons, port 1's status/change/reset/polls/clears/final
        // status, and the empty ports' statuses.
        let class_requests: Vec<[u8; 8]> = setups
            .iter()
            .copied()
            .filter(|setup| setup[0] & 0x60 == 0x20)
            .collect();
        // (The reset's two status polls are the same SETUP packet, recorded once.)
        assert_eq!(
            class_requests,
            [
                [0xA0, 0x06, 0x00, 0x29, 0x00, 0x00, 0x08, 0x00], // GET_DESCRIPTOR hub class
                [0x23, 0x03, 0x08, 0x00, 0x01, 0x00, 0x00, 0x00], // SET_FEATURE PORT_POWER 1
                [0x23, 0x03, 0x08, 0x00, 0x02, 0x00, 0x00, 0x00],
                [0x23, 0x03, 0x08, 0x00, 0x03, 0x00, 0x00, 0x00],
                [0x23, 0x03, 0x08, 0x00, 0x04, 0x00, 0x00, 0x00],
                [0xA3, 0x00, 0x00, 0x00, 0x01, 0x00, 0x04, 0x00], // GET_STATUS port 1
                [0x23, 0x01, 0x10, 0x00, 0x01, 0x00, 0x00, 0x00], /* CLEAR_FEATURE
                                                                   * C_PORT_CONNECTION */
                [0x23, 0x03, 0x04, 0x00, 0x01, 0x00, 0x00, 0x00], // SET_FEATURE PORT_RESET 1
                [0xA3, 0x00, 0x00, 0x00, 0x01, 0x00, 0x04, 0x00], // polls: reset done on the 2nd
                [0x23, 0x01, 0x11, 0x00, 0x01, 0x00, 0x00, 0x00], // CLEAR_FEATURE C_PORT_ENABLE
                [0x23, 0x01, 0x14, 0x00, 0x01, 0x00, 0x00, 0x00], // CLEAR_FEATURE C_PORT_RESET
                [0xA3, 0x00, 0x00, 0x00, 0x01, 0x00, 0x04, 0x00], // final status: enabled
                [0xA3, 0x00, 0x00, 0x00, 0x02, 0x00, 0x04, 0x00], // ports 2-4: empty
                [0xA3, 0x00, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00],
                [0xA3, 0x00, 0x00, 0x00, 0x04, 0x00, 0x04, 0x00],
            ]
        );
        // The device requests around them: the hub's five, the keyboard's five.
        let device_requests: Vec<[u8; 8]> = setups
            .iter()
            .copied()
            .filter(|setup| setup[0] & 0x60 == 0x00)
            .collect();
        assert_eq!(
            device_requests,
            [
                [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x08, 0x00],
                [0x00, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00],
                [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00],
                [0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 0x09, 0x00],
                [0x00, 0x09, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00],
                [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x08, 0x00],
                [0x00, 0x05, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00],
                [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00],
                [0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 0x09, 0x00],
                [0x00, 0x09, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00],
            ]
        );
    }

    /// A hub whose downstream ports have nothing connected brings its ports up (power, status)
    /// but finds no device: no reset, no downstream enumeration, and the hub itself is the
    /// discover's result.
    #[test]
    fn a_disconnected_downstream_port_is_not_enumerated() {
        // Nothing connected on any downstream port (the rig's connect is undone).
        let (info, hub_steps, setups, next_address) =
            run_discover(|sim| sim.hub_set_connected(1, false));
        let info = info.expect("the hub itself enumerates");

        assert_eq!(info.address, 1);
        assert_eq!(next_address, 2, "only the hub took an address");
        assert!(
            !hub_steps.iter().any(|step| matches!(
                step,
                HubStep::PortConnected { .. }
                    | HubStep::PortReset { .. }
                    | HubStep::DownstreamDevice { .. }
            )),
            "no port had a device"
        );
        // The disconnect's change bit was still reported and cleared.
        assert!(hub_steps.iter().any(|step| matches!(
            step,
            HubStep::PortChange {
                change: HUB_C_PORT_CONNECTION,
                ..
            }
        )));
        // No PORT_RESET went out (only power and status requests).
        assert!(!setups
            .iter()
            .any(|setup| setup[0] == 0x23 && setup[1] == 0x03 && setup[2] == 0x04));
        // 5 hub enumeration + 1 hub descriptor + 4 power + 4 status + 1 change clear
        // (the disconnect latched C_PORT_CONNECTION) = 15 transfers.
        assert_eq!(setups.len(), 15);
    }

    /// An over-current downstream port is reported and left alone: no reset, no enumeration
    /// behind it, and the over-current change is acknowledged.
    #[test]
    fn an_over_current_downstream_port_is_reported_and_skipped() {
        let (info, hub_steps, setups, next_address) =
            run_discover(|sim| sim.hub_set_over_current(1));
        let info = info.expect("the hub itself enumerates");

        assert_eq!(info.address, 1);
        assert_eq!(next_address, 2);
        assert!(hub_steps
            .iter()
            .any(|step| matches!(step, HubStep::PortOverCurrent { port: 1, .. })));
        assert!(hub_steps.iter().any(|step| matches!(
            step,
            HubStep::PortChange {
                change,
                ..
            } if change & HUB_C_PORT_OVER_CURRENT != 0
        )));
        assert!(
            !hub_steps.iter().any(|step| matches!(
                step,
                HubStep::PortReset { .. } | HubStep::DownstreamDevice { .. }
            )),
            "an over-current port is never reset or enumerated"
        );
        // The over-current change was cleared (CLEAR_FEATURE 19 went out).
        assert!(setups
            .iter()
            .any(|setup| setup[0] == 0x23 && setup[1] == 0x01 && setup[2] == 0x13));
        // No PORT_RESET went out.
        assert!(!setups
            .iter()
            .any(|setup| setup[0] == 0x23 && setup[1] == 0x03 && setup[2] == 0x04));
    }

    /// A hub class descriptor reporting 255 ports is clamped to [`MAX_TRACKED_PORTS`] (32) at
    /// the source: the power and status requests go out for ports 1..=32 only, and port 1's
    /// device is still found and enumerated.
    #[test]
    fn a_hub_descriptor_reporting_255_ports_is_clamped_to_the_tracked_ports() {
        let (info, hub_steps, setups, next_address) =
            run_discover(|sim| sim.hub_set_descriptor_ports(255));
        let info = info.expect("the hub itself enumerates");
        assert_eq!(info.address, 1);

        // The hub descriptor step reports the clamped count.
        assert!(hub_steps.iter().any(|step| matches!(
            step,
            HubStep::HubDescriptor {
                ports: MAX_TRACKED_PORTS,
                ..
            }
        )));

        // Power went out for exactly ports 1..=32, and no class request addresses a port
        // beyond the clamp.
        let power_ports: Vec<u8> = setups
            .iter()
            .filter(|s| s[0] == 0x23 && s[1] == 0x03 && s[2] == 0x08)
            .map(|s| s[4])
            .collect();
        assert_eq!(power_ports, (1..=MAX_TRACKED_PORTS).collect::<Vec<u8>>());
        assert!(setups
            .iter()
            .filter(|s| s[0] & 0x60 == 0x20)
            .all(|s| s[4] <= MAX_TRACKED_PORTS));

        // Port 1's device was still found and enumerated (the keyboard took address 2).
        assert!(hub_steps
            .iter()
            .any(|step| matches!(step, HubStep::DownstreamDevice { port: 1, .. })));
        assert_eq!(next_address, 3);
    }

    /// A SET_FEATURE PORT_RESET the hub refuses (stalls) is reported as failed and the reset
    /// poll loop is skipped: port 1 is read only once (the initial status, no polls and no
    /// final read-back), and no downstream device is enumerated.
    #[test]
    fn a_failed_port_reset_is_reported_and_not_polled() {
        let (info, hub_steps, setups, next_address) = run_discover(|sim| sim.hub_fail_reset());
        let info = info.expect("the hub itself enumerates");
        assert_eq!(info.address, 1);
        assert_eq!(next_address, 2, "only the hub took an address");

        assert!(hub_steps.iter().any(|step| matches!(
            step,
            HubStep::Failed {
                at: "set port reset",
                ..
            }
        )));
        assert!(hub_steps.iter().any(|step| matches!(
            step,
            HubStep::PortReset {
                port: 1,
                completed: false,
                ..
            }
        )));
        assert!(!hub_steps.iter().any(|step| matches!(
            step,
            HubStep::DownstreamDevice { .. } | HubStep::PortEnabled { port: 1, .. }
        )));

        // Port 1's status was read exactly once: the initial read, no reset polls, no
        // read-back after the refused SET_FEATURE.
        let port1_status_reads = setups
            .iter()
            .filter(|s| s[0] == 0xA3 && s[4] == 0x01)
            .count();
        assert_eq!(
            port1_status_reads, 1,
            "no reset polls after the refused SET_FEATURE"
        );
    }
}
