//! USB HID — the boot-protocol keyboard and mouse: the slice that claims an enumerated
//! device's HID interface (class 0x03) during enumeration, puts it in the boot protocol
//! (SET_PROTOCOL), and turns the reports its interrupt-IN endpoint carries into input events
//! on the console's key-event seam.
//!
//! - this file's top half: the interface discovery ([`find_interface`], reading the enumerated
//!   device's configuration descriptor for a class-0x03 interface with an interrupt-IN endpoint),
//!   the SET_PROTOCOL(boot) class request ([`set_boot_protocol`]), and [`attach`], which runs both
//!   and hands back the claimed [`HidDevice`].
//! - [`KbdDecoder`]: the boot keyboard's 8-byte input report — the modifier bitmap, the reserved
//!   byte, the six-key array — decoded into key event records: modifier and key transitions against
//!   the previous report, rollover (all six slots 0x01) ignored, the shipped US layout answering
//!   the virtual key and character. Host-tested against fake reports.
//! - [`MouseDecoder`]: the boot mouse report — buttons bitmap, X and Y deltas, the wheel — into
//!   button transitions and motion. Host-tested the same way.
//! - [`report`]: the boot-protocol report decoders (keyboard and mouse), host-tested against fake
//!   reports.
//! - `poll` (host-tested): the claimed devices' table, the poller's once-guard, and one
//!   controller's pass of the poller — one interrupt-IN poll outstanding per controller,
//!   round-robin across its devices, with CLEAR_FEATURE(ENDPOINT_HALT) + toggle reset on a stall,
//!   an error or a cancel.
//! - `target` (on target): the poller thread itself — it wakes every millisecond and when the
//!   controller's interrupt fires ([`wake`]), runs one pass per controller through `poll::step`,
//!   and submits the arrived reports' events through [`crate::csr::key_event`] (keys) or the mouse
//!   class service (mouse).

use super::r#enum::{self, control_transfer, DeviceInfo};
use super::uhci::transfer::SETUP_BYTES;
use super::{CompletionStatus, HostController};

mod poll;
pub mod report;
#[cfg(target_arch = "x86")]
mod target;

pub use report::{KbdDecoder, MouseDecoder};
#[cfg(target_arch = "x86")]
pub use target::{claim, start_poller, wake};

// --- The HID class, the requests and the reports -------------------------------------------------

/// The HID interface class.
pub const HID_INTERFACE_CLASS: u8 = 0x03;
/// bmRequestType: host to device, class request, interface recipient (SET_PROTOCOL's).
pub const BM_HOST_TO_DEVICE_CLASS_INTERFACE: u8 = 0x21;
/// bRequest: SET_PROTOCOL (HID 1.11 §7.2.6).
pub const REQ_SET_PROTOCOL: u8 = 0x0B;
/// bmRequestType: host to device, standard request, endpoint recipient (CLEAR_FEATURE's).
pub const BM_HOST_TO_DEVICE_STANDARD_ENDPOINT: u8 = 0x02;
/// bRequest: CLEAR_FEATURE (USB 2.0 §9.4).
pub const REQ_CLEAR_FEATURE: u8 = 0x01;
/// wValue of CLEAR_FEATURE naming ENDPOINT_HALT (USB 2.0 §9.4.5).
pub const FEATURE_ENDPOINT_HALT: u16 = 0x0000;
/// wValue of SET_PROTOCOL for the boot protocol.
pub const BOOT_PROTOCOL: u16 = 0;
/// The boot keyboard's interface subclass and protocol (HID 1.11 §6.2.1).
pub const HID_SUBCLASS_BOOT: u8 = 0x01;
/// The boot keyboard's interface protocol.
pub const HID_PROTOCOL_KEYBOARD: u8 = 0x01;
/// The boot mouse's interface protocol.
pub const HID_PROTOCOL_MOUSE: u8 = 0x02;

/// The boot keyboard input report's size: modifier bitmap, reserved byte, six keycodes.
pub const REPORT_BYTES: usize = 8;
/// The keycode in every slot when the device reports rollover (ErrorRollOver).
pub const ROLLOVER: u8 = 0x01;
/// The boot mouse report's minimum size: buttons, X, Y (the wheel is a fourth byte).
pub const MOUSE_REPORT_MIN: usize = 3;

/// The kind of HID device a claimed interface is, by its boot protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidKind {
    /// Boot protocol keyboard (protocol 0x01).
    Keyboard,
    /// Boot protocol mouse (protocol 0x02).
    Mouse,
    /// Another HID protocol: claimed and polled, its reports not decoded.
    Other(u8),
}

/// A configuration descriptor's HID interface: its number, its protocol, and its
/// interrupt-IN endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidInterface {
    /// bInterfaceNumber.
    pub number: u8,
    /// bInterfaceProtocol (0x01 keyboard, 0x02 mouse, under the boot subclass).
    pub protocol: u8,
    /// The interrupt-IN endpoint's address (bit 7 set).
    pub ep_in: u8,
    /// The interrupt endpoint's maximum packet size.
    pub max_packet: u16,
}

/// How much of a configuration descriptor [`find_interface`] reads: the first interfaces and
/// their endpoints sit well inside this.
const CONFIG_READ: usize = 512;

/// Walk a configuration descriptor's TLV chain for its first HID interface (class 0x03) with an
/// interrupt-IN endpoint: the interface descriptors (type 0x04) mark the current interface,
/// the endpoint descriptors (type 0x05) under a HID one contribute their interrupt-IN endpoint.
pub(crate) fn parse_hid_interface(desc: &[u8]) -> Option<HidInterface> {
    if desc.len() < 9 || desc[0] != 9 || desc[1] != 0x02 {
        return None;
    }
    let mut current: Option<HidInterface> = None;
    let mut index = 9;
    while index + 2 <= desc.len() {
        let len = desc[index] as usize;
        let kind = desc[index + 1];
        if len < 2 || index + len > desc.len() {
            break;
        }
        match kind {
            0x04 if len >= 9 => {
                // A new interface starts: the accumulator resets, so a second HID interface
                // cannot merge its endpoint into the first one's.
                if let Some(interface) = current.take() {
                    if interface.ep_in != 0 {
                        return Some(interface);
                    }
                }
                current = (desc[index + 5] == HID_INTERFACE_CLASS).then(|| HidInterface {
                    number: desc[index + 2],
                    protocol: desc[index + 7],
                    ep_in: 0,
                    max_packet: 0,
                });
            }
            0x05 if len >= 7 => {
                if let Some(interface) = current.as_mut() {
                    let ep_address = desc[index + 2];
                    let attributes = desc[index + 3];
                    let max_packet = u16::from_le_bytes([desc[index + 4], desc[index + 5]]);
                    // An interrupt endpoint, IN direction.
                    if attributes & 0x03 == 0x03 && ep_address & 0x80 != 0 {
                        interface.ep_in = ep_address;
                        interface.max_packet = max_packet;
                    }
                }
            }
            _ => {}
        }
        index += len;
    }
    current.filter(|interface| interface.ep_in != 0)
}

/// Read the device at `address`'s configuration descriptor and find its HID interface (class
/// 0x03) with an interrupt-IN endpoint. None when the configuration cannot be read,
/// carries no such interface, or the interface has no interrupt-IN endpoint.
pub fn find_interface<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    config_total_len: u16,
    pump: &mut dyn FnMut(&mut HC),
) -> Option<HidInterface> {
    if (config_total_len as usize).min(CONFIG_READ) < 9 + 9 + 7 {
        return None;
    }
    let mut buffer = [0u8; SETUP_BYTES + CONFIG_READ];
    let got = r#enum::read_config_descriptor(
        controller,
        address,
        config_total_len,
        &mut buffer,
        &mut |_| {},
        pump,
    )?;
    parse_hid_interface(&buffer[SETUP_BYTES..SETUP_BYTES + got])
}

/// Put the interface `number` of the device at `address` in the boot protocol
/// (SET_PROTOCOL, wValue 0). False when the request does not complete cleanly.
pub fn set_boot_protocol<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    number: u8,
    pump: &mut dyn FnMut(&mut HC),
) -> bool {
    let mut buffer = [0u8; 8];
    buffer.copy_from_slice(&r#enum::setup_packet(
        BM_HOST_TO_DEVICE_CLASS_INTERFACE,
        REQ_SET_PROTOCOL,
        BOOT_PROTOCOL,
        u16::from(number),
        0,
    ));
    control_transfer(
        controller,
        address,
        &mut buffer,
        false,
        "set protocol",
        &mut |_| {},
        pump,
    )
    .is_some_and(|completion| completion.status == CompletionStatus::Completed)
}

/// CLEAR_FEATURE(ENDPOINT_HALT) to `endpoint` of the device at `address` (USB 2.0 §9.4.5): the
/// device's data toggle for the endpoint returns to DATA0, so the host side's
/// [`HostController::reset_toggle`] can be matched to it. False when the request does not
/// complete cleanly.
pub fn clear_halt<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    endpoint: u8,
    pump: &mut dyn FnMut(&mut HC),
) -> bool {
    let mut buffer = [0u8; SETUP_BYTES];
    buffer.copy_from_slice(&r#enum::setup_packet(
        BM_HOST_TO_DEVICE_STANDARD_ENDPOINT,
        REQ_CLEAR_FEATURE,
        FEATURE_ENDPOINT_HALT,
        u16::from(endpoint),
        0,
    ));
    control_transfer(
        controller,
        address,
        &mut buffer,
        false,
        "clear halt",
        &mut |_| {},
        pump,
    )
    .is_some_and(|completion| completion.status == CompletionStatus::Completed)
}

/// A claimed HID device: where its interrupt-IN endpoint is, and the decoders' state.
#[derive(Clone, Debug)]
pub struct HidDevice {
    /// The device's controller's index in the USB registry.
    pub controller_index: usize,
    /// The device's address.
    pub address: u8,
    /// The interrupt-IN endpoint's address (bit 7 set).
    pub endpoint: u8,
    /// The interrupt endpoint's maximum packet size.
    pub max_packet: u16,
    /// What the interface is.
    pub kind: HidKind,
    /// The outstanding poll's report buffer (the URB's IN destination, kept alive across the
    /// submit→poll sequence).
    report: [u8; REPORT_BYTES],
    /// The keyboard report decoder's state.
    keyboard: KbdDecoder,
    /// The mouse report decoder's state.
    mouse: MouseDecoder,
}

/// Claim the HID device an enumerated device carries: find its HID interface in its
/// configuration descriptor, put the interface in the boot protocol, and hand back the device
/// for the poller. None when the device has no HID interface or refuses the boot protocol.
pub fn attach<HC: HostController + ?Sized>(
    controller: &mut HC,
    info: &DeviceInfo,
    controller_index: usize,
    pump: &mut dyn FnMut(&mut HC),
) -> Option<HidDevice> {
    let interface = find_interface(controller, info.address, info.config_total_len, pump)?;
    if !set_boot_protocol(controller, info.address, interface.number, pump) {
        return None;
    }
    let kind = match interface.protocol {
        HID_PROTOCOL_KEYBOARD => HidKind::Keyboard,
        HID_PROTOCOL_MOUSE => HidKind::Mouse,
        other => HidKind::Other(other),
    };
    Some(HidDevice {
        controller_index,
        address: info.address,
        endpoint: interface.ep_in,
        max_packet: interface.max_packet,
        kind,
        report: [0; REPORT_BYTES],
        keyboard: KbdDecoder::new(),
        mouse: MouseDecoder::new(),
    })
}

#[cfg(test)]
mod tests {

    use std::vec::Vec;

    use super::*;
    use crate::hw::usb::uhci::sim::Sim;
    use crate::hw::usb::uhci::td::Td;
    use crate::hw::usb::uhci::{Uhci, DATA_BYTES, ENTRY_TERMINATE, FRAME_LIST_ENTRIES, TD_SLOTS};

    const TDS_BUS: u32 = 0x0050_1000;
    const DATA_BUS: u32 = 0x0050_2000;

    // --- The interface parser and the attach sequence
    // ---------------------------------------------

    /// QEMU's usb-kbd configuration descriptor: 34 bytes, one HID interface (class 0x03,
    /// subclass 0x01, protocol 0x01) with a HID class descriptor and an interrupt-IN 0x81,
    /// 8-byte packets.
    const KBD_CONFIG: [u8; 34] = [
        0x09, 0x02, 0x22, 0x00, 0x01, 0x01, 0x00, 0xA0, 0x32, // configuration
        0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x01, 0x01,
        0x00, // interface: HID, boot, keyboard
        0x09, 0x21, 0x01, 0x01, 0x00, 0x01, 0x22, 0x3F, 0x00, // HID class descriptor
        0x07, 0x05, 0x81, 0x03, 0x08, 0x00, 0x0A, // interrupt IN 1, 8 bytes
    ];
    /// A boot mouse configuration: class 0x03, protocol 0x02, interrupt-IN 0x82, 4-byte packets.
    const MOUSE_CONFIG: [u8; 34] = [
        0x09, 0x02, 0x22, 0x00, 0x01, 0x01, 0x00, 0xA0, 0x32, // configuration
        0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x01, 0x02, 0x00, // interface: HID, boot, mouse
        0x09, 0x21, 0x01, 0x01, 0x00, 0x01, 0x22, 0x50, 0x00, // HID class descriptor
        0x07, 0x05, 0x82, 0x03, 0x04, 0x00, 0x0A, // interrupt IN 2, 4 bytes
    ];

    /// The configuration descriptor parser finds the HID interface's interrupt-IN endpoint and
    /// skips other interfaces, non-interrupt and OUT endpoints; a non-HID configuration yields
    /// nothing.
    #[test]
    fn the_interface_parser_finds_the_hid_interrupt_endpoint() {
        assert_eq!(
            parse_hid_interface(&KBD_CONFIG),
            Some(HidInterface {
                number: 0,
                protocol: HID_PROTOCOL_KEYBOARD,
                ep_in: 0x81,
                max_packet: 8,
            })
        );
        assert_eq!(
            parse_hid_interface(&MOUSE_CONFIG),
            Some(HidInterface {
                number: 0,
                protocol: HID_PROTOCOL_MOUSE,
                ep_in: 0x82,
                max_packet: 4,
            })
        );
        // A bulk interface only: no interrupt endpoint, nothing found.
        let mut desc = Vec::new();
        desc.extend_from_slice(&[0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32]);
        desc.extend_from_slice(&[0x09, 0x04, 0x00, 0x00, 0x01, 0x08, 0x06, 0x50, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x81, 0x02, 0x40, 0x00, 0x00]); // bulk IN
        assert_eq!(parse_hid_interface(&desc), None);
        // A HID interface whose only endpoint is interrupt OUT: nothing.
        let mut desc = Vec::new();
        desc.extend_from_slice(&[0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0xA0, 0x32]);
        desc.extend_from_slice(&[0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x01, 0x01, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x01, 0x03, 0x08, 0x00, 0x0A]); // interrupt OUT
        assert_eq!(parse_hid_interface(&desc), None);
        // The first complete HID interface wins: a non-HID interface first, then the HID one.
        let mut desc = Vec::new();
        desc.extend_from_slice(&[0x09, 0x02, 0x29, 0x00, 0x02, 0x01, 0x00, 0xA0, 0x32]);
        desc.extend_from_slice(&[0x09, 0x04, 0x00, 0x00, 0x01, 0x08, 0x06, 0x50, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x81, 0x02, 0x40, 0x00, 0x00]);
        desc.extend_from_slice(&[0x09, 0x04, 0x01, 0x00, 0x01, 0x03, 0x01, 0x01, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x82, 0x03, 0x08, 0x00, 0x0A]);
        assert_eq!(
            parse_hid_interface(&desc),
            Some(HidInterface {
                number: 1,
                protocol: HID_PROTOCOL_KEYBOARD,
                ep_in: 0x82,
                max_packet: 8,
            })
        );
        assert_eq!(parse_hid_interface(&[]), None);
    }

    /// A Uhci over a fresh simulated controller (the register file and the schedule memory are
    /// leaked for the 'static the controller holds).
    fn sim_uhci() -> Uhci<'static, &'static mut Sim> {
        let sim: &'static mut Sim = Box::leak(Box::new(Sim::new(0xC000)));
        let entries: &'static mut [u32; FRAME_LIST_ENTRIES] =
            Box::leak(Box::new([ENTRY_TERMINATE; FRAME_LIST_ENTRIES]));
        let tds: &'static mut [Td; TD_SLOTS] = Box::leak(Box::new([Td::default(); TD_SLOTS]));
        let data: &'static mut [u8; DATA_BYTES] = Box::leak(Box::new([0u8; DATA_BYTES]));
        sim.attach_schedule(entries, tds, TDS_BUS);
        sim.attach_data(data, DATA_BUS);
        Uhci::with_schedule(
            sim,
            0xC000,
            0x0050_0000,
            entries,
            TDS_BUS,
            tds,
            DATA_BUS,
            data,
        )
    }

    /// The pump that records every staged SETUP packet into `setups` and runs a frame per poll.
    fn recording_pump(
        setups: &mut Vec<[u8; 8]>,
    ) -> impl FnMut(&mut Uhci<'_, &'static mut Sim>) + '_ {
        move |hc| {
            let setup: [u8; 8] = hc.io_mut().staged(0, 8).try_into().unwrap();
            if setups.last() != Some(&setup) {
                setups.push(setup);
            }
            hc.io_mut().run_frame();
        }
    }

    /// [`attach`] over the simulated controller: the configuration descriptor is read with one
    /// control transfer, SET_PROTOCOL(boot) goes out to the interface (pinned byte for byte),
    /// and the claimed device comes back with the endpoint and kind.
    #[test]
    fn attach_reads_the_config_and_sets_the_boot_protocol() {
        let mut uhci = sim_uhci();
        uhci.io_mut().queue_response(&KBD_CONFIG);
        let mut setups: Vec<[u8; 8]> = Vec::new();
        let mut pump = recording_pump(&mut setups);
        let info = DeviceInfo {
            port: 1,
            address: 2,
            class: 0x00,
            max_packet0: 8,
            vendor: 0x0627,
            product: 0x0001,
            configurations: 1,
            config_value: 1,
            config_total_len: KBD_CONFIG.len() as u16,
        };
        let device = attach(&mut uhci, &info, 0, &mut pump).expect("the keyboard is claimed");
        drop(pump);
        assert_eq!(
            setups,
            [
                [0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 0x22, 0x00], /* GET_DESCRIPTOR config, 34
                                                                   * bytes */
                [0x21, 0x0B, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // SET_PROTOCOL boot, interface 0
            ]
        );
        assert_eq!(device.controller_index, 0);
        assert_eq!(device.address, 2);
        assert_eq!(device.endpoint, 0x81);
        assert_eq!(device.max_packet, 8);
        assert_eq!(device.kind, HidKind::Keyboard);
    }

    /// [`clear_halt`] sends CLEAR_FEATURE(ENDPOINT_HALT) — bmRequestType 0x02, bRequest 0x01,
    /// wValue 0, wIndex the endpoint — to the device and reports a clean completion.
    #[test]
    fn clear_halt_sends_clear_feature_endpoint_halt() {
        let mut uhci = sim_uhci();
        let mut setups: Vec<[u8; 8]> = Vec::new();
        let mut pump = recording_pump(&mut setups);
        assert!(clear_halt(&mut uhci, 2, 0x81, &mut pump));
        drop(pump);
        assert_eq!(
            setups,
            [[0x02, 0x01, 0x00, 0x00, 0x81, 0x00, 0x00, 0x00]] /* CLEAR_FEATURE(ENDPOINT_HALT)
                                                                * ep 0x81 */
        );
    }
}
