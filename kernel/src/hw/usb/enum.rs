//! Device enumeration on a root-hub port — the hub driver's second slice: once a port's
//! bring-up ([`super::hub::bring_up_ports`]) found a device connected, enabled and reset, the
//! device is enumerated over the control seam ([`super::HostController`]'s submit/poll):
//! GET_DESCRIPTOR device (8, then 18 bytes) at address 0, SET_ADDRESS to a free address,
//! GET_DESCRIPTOR device and configuration at the new address, SET_CONFIGURATION. Each step
//! is reported through `report` as it completes.
//!
//! The sequence runs over any [`HostController`], so the host tests drive it through a UHCI
//! register machine over a simulated register file (the simulated device answers the IN data
//! stages), and the target through the claimed controller. Every control transfer is
//! completion-driven: submitted, then polled (with `pump` run between polls) until the
//! controller reports its completion.

use core::fmt;

use super::uhci::transfer::SETUP_BYTES;
use super::{wait, CompletionStatus, HostController, Transfer, Urb};

// --- The standard device requests the enumeration sends ------------------------------------------

/// bmRequestType: host to device, standard request, device recipient.
pub const BM_HOST_TO_DEVICE: u8 = 0x00;
/// bmRequestType: device to host, standard request, device recipient.
pub const BM_DEVICE_TO_HOST: u8 = 0x80;
/// bRequest: GET_DESCRIPTOR.
pub const REQ_GET_DESCRIPTOR: u8 = 0x06;
/// bRequest: SET_ADDRESS.
pub const REQ_SET_ADDRESS: u8 = 0x05;
/// bRequest: SET_CONFIGURATION.
pub const REQ_SET_CONFIGURATION: u8 = 0x09;
/// The device descriptor's type, in wValue's high byte.
pub const DESC_DEVICE: u16 = 0x01;
/// The configuration descriptor's type, in wValue's high byte.
pub const DESC_CONFIG: u16 = 0x02;

/// The control endpoint, IN direction (endpoint number 0, bit 7 set).
pub const EP_CONTROL_IN: u8 = 0x80;
/// The control endpoint, OUT direction (endpoint number 0).
pub const EP_CONTROL_OUT: u8 = 0x00;

/// The 8-byte SETUP packet of a standard device request (all fields little-endian).
pub const fn setup_packet(
    bm_request_type: u8,
    b_request: u8,
    w_value: u16,
    w_index: u16,
    w_length: u16,
) -> [u8; 8] {
    [
        bm_request_type,
        b_request,
        (w_value & 0xFF) as u8,
        (w_value >> 8) as u8,
        (w_index & 0xFF) as u8,
        (w_index >> 8) as u8,
        (w_length & 0xFF) as u8,
        (w_length >> 8) as u8,
    ]
}

/// Read a little-endian u16 at `at` in `bytes`.
pub(crate) const fn le16(bytes: &[u8], at: usize) -> u16 {
    (bytes[at] as u16) | ((bytes[at + 1] as u16) << 8)
}

// --- The enumeration steps, reported as the sequence runs ---------------------------------------

/// Which descriptor a GET_DESCRIPTOR step asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Descriptor {
    /// The device descriptor.
    Device,
    /// The configuration descriptor.
    Config,
}

impl Descriptor {
    /// The descriptor's name in the reports.
    pub const fn name(self) -> &'static str {
        match self {
            Descriptor::Device => "device",
            Descriptor::Config => "config",
        }
    }
}

/// One enumeration step, reported as the sequence runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnumStep {
    /// A GET_DESCRIPTOR completed: how many bytes came back of the requested.
    GetDescriptor {
        /// The address the request ran on.
        address: u8,
        /// The descriptor asked for.
        desc: Descriptor,
        /// The requested length (wLength).
        requested: u16,
        /// The bytes the device sent.
        received: u32,
    },
    /// The device's address was set.
    SetAddress {
        /// The address before (0, the default).
        from: u8,
        /// The address assigned.
        to: u8,
    },
    /// The device descriptor's fields, read at the new address.
    Device {
        /// The device's new address.
        address: u8,
        /// bDeviceClass (0x09 for a hub).
        class: u8,
        /// bMaxPacketSize0.
        max_packet: u8,
        /// idVendor.
        vendor: u16,
        /// idProduct.
        product: u16,
        /// bNumConfigurations.
        configurations: u8,
    },
    /// The configuration descriptor's header fields, read at the new address.
    Config {
        /// The device's address.
        address: u8,
        /// wTotalLength.
        total_len: u16,
        /// bNumInterfaces.
        interfaces: u8,
        /// bConfigurationValue.
        value: u8,
    },
    /// The device's configuration was set.
    SetConfiguration {
        /// The device's address.
        address: u8,
        /// The configuration set (wValue).
        value: u16,
    },
    /// A step failed: the transfer did not complete cleanly.
    Failed {
        /// What the sequence was doing.
        at: &'static str,
    },
}

impl fmt::Display for EnumStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EnumStep::GetDescriptor {
                address,
                desc,
                requested,
                received,
            } => write!(
                f,
                "get {} descriptor: {received}/{requested} bytes, address {address}",
                desc.name()
            ),
            EnumStep::SetAddress { to, .. } => write!(f, "set address {to}"),
            EnumStep::Device {
                address,
                class,
                max_packet,
                vendor,
                product,
                configurations,
            } => write!(
                f,
                "device class {class:02x} {vendor:04x}:{product:04x}, max packet {max_packet}, {configurations} config(s), address {address}"
            ),
            EnumStep::Config {
                address,
                total_len,
                interfaces,
                value,
            } => write!(
                f,
                "config {value}: {total_len} bytes, {interfaces} interface(s), address {address}"
            ),
            EnumStep::SetConfiguration { address, value } => {
                write!(f, "set configuration {value}, address {address}")
            }
            EnumStep::Failed { at } => write!(f, "failed at {at}"),
        }
    }
}

/// A device that enumerated successfully on a port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// The port the device sits on (1-based; the last element of its path through hubs).
    pub port: u8,
    /// The address assigned to it.
    pub address: u8,
    /// bDeviceClass, from the device descriptor (0x09 for a hub).
    pub class: u8,
    /// bMaxPacketSize0, from the device descriptor.
    pub max_packet0: u8,
    /// idVendor.
    pub vendor: u16,
    /// idProduct.
    pub product: u16,
    /// bNumConfigurations.
    pub configurations: u8,
    /// bConfigurationValue of the configuration descriptor read.
    pub config_value: u8,
    /// wTotalLength of the configuration descriptor read.
    pub config_total_len: u16,
}

// --- The control transfer over the seam
// -----------------------------------------------------------

/// Run one control transfer to completion: submit it, then wait for it
/// ([`wait::await_completion`]) — polling, running `pump` between polls so the host tests drive
/// the simulated controller's frames while the target's pump lets the real controller run by
/// itself — for at most [`wait::CONTROL_TIMEOUT_US`]; a transfer that has not completed by then
/// is cancelled, so the controller takes the next one. The URB's buffer carries the whole
/// transfer: bytes 0..8 the SETUP packet, the rest the data stage. None when the submission was
/// refused or the completion never came, reported as [`EnumStep::Failed`] `at`. Shared with the
/// hub driver's class requests ([`super::hub`]), which map the failure report onto their own
/// step type.
pub(crate) fn control_transfer<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    buffer: &mut [u8],
    data_in: bool,
    at: &'static str,
    report: &mut dyn FnMut(EnumStep),
    pump: &mut dyn FnMut(&mut HC),
) -> Option<super::Completion> {
    // Reborrow the buffer into the URB, so `buffer` stays usable for the poll's destination
    // (the URB's last use is the submit; the buffer is alive here across the whole loop, which
    // is what keeps the IN copy-back sound).
    let transfer = if data_in {
        Transfer::In(&mut *buffer)
    } else {
        Transfer::Out(&*buffer)
    };
    let urb = Urb {
        address,
        endpoint: if data_in {
            EP_CONTROL_IN
        } else {
            EP_CONTROL_OUT
        },
        transfer,
    };
    if wait::submit(controller, &urb).is_err() {
        report(EnumStep::Failed { at });
        return None;
    }
    // The wait takes the URB's live data stage as the IN copy-back destination.
    let completion = wait::await_completion(
        controller,
        &mut buffer[SETUP_BYTES..],
        wait::CONTROL_TIMEOUT_US,
        pump,
    );
    if completion.status == CompletionStatus::TimedOut {
        report(EnumStep::Failed { at });
        return None;
    }
    Some(completion)
}

/// Read the device at `address`'s configuration descriptor over the control seam into
/// `buffer` (its length past the 8-byte SETUP packet bounds the read), reported through `report`
/// as [`control_transfer`] does. How many descriptor bytes came back, or None when the
/// transfer did not complete cleanly or came back short. Shared by the class drivers' interface
/// discovery (mass storage, HID), which parse what it read.
pub(crate) fn read_config_descriptor<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    config_total_len: u16,
    buffer: &mut [u8],
    report: &mut dyn FnMut(EnumStep),
    pump: &mut dyn FnMut(&mut HC),
) -> Option<usize> {
    let room = buffer.len().saturating_sub(SETUP_BYTES);
    let read = (config_total_len as usize).min(room);
    if read < 9 {
        return None;
    }
    let want = read as u16;
    buffer[..SETUP_BYTES].copy_from_slice(&setup_packet(
        BM_DEVICE_TO_HOST,
        REQ_GET_DESCRIPTOR,
        DESC_CONFIG << 8,
        0,
        want,
    ));
    let completion = control_transfer(
        controller,
        address,
        &mut buffer[..SETUP_BYTES + read],
        true,
        "get config descriptor",
        report,
        pump,
    )?;
    if completion.status != CompletionStatus::Completed
        || completion.transferred < 9
        || completion.transferred as usize > read
    {
        return None;
    }
    Some(completion.transferred as usize)
}

/// Why an enumeration stopped short of a configured device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnumFailed {
    /// The SET_ADDRESS went out: the device may have taken the address, whatever the rest of
    /// the sequence did, so the address must not be handed to another device on the bus.
    pub address_sent: bool,
}

/// Enumerate the device on root-hub `port`: GET_DESCRIPTOR device (8 bytes, then the full 18)
/// at address 0, SET_ADDRESS to `address`, GET_DESCRIPTOR device and configuration at the new
/// address, then SET_CONFIGURATION with the configuration descriptor's value. Each step is
/// reported through `report` as it completes; `pump` runs between completion polls (the host
/// tests run the simulated controller's frames through it). The enumerated device, or why a
/// step failed (reported as [`EnumStep::Failed`]): once the SET_ADDRESS was submitted the
/// address counts as taken ([`EnumFailed::address_sent`]), a stall or a lost status stage
/// included, since the device may have accepted it.
pub fn enumerate_device<HC: HostController + ?Sized>(
    controller: &mut HC,
    port: u8,
    address: u8,
    report: &mut dyn FnMut(EnumStep),
    pump: &mut dyn FnMut(&mut HC),
) -> Result<DeviceInfo, EnumFailed> {
    let before = EnumFailed {
        address_sent: false,
    };
    let after = EnumFailed { address_sent: true };
    // GET_DESCRIPTOR device, 8 bytes, at the default address 0.
    let mut buffer = [0u8; SETUP_BYTES + 8];
    buffer[..SETUP_BYTES].copy_from_slice(&setup_packet(
        BM_DEVICE_TO_HOST,
        REQ_GET_DESCRIPTOR,
        DESC_DEVICE << 8,
        0,
        8,
    ));
    let completion = control_transfer(
        controller,
        0,
        &mut buffer,
        true,
        "get device descriptor (8)",
        report,
        pump,
    )
    .ok_or(before)?;
    if completion.status != CompletionStatus::Completed || completion.transferred < 8 {
        report(EnumStep::Failed {
            at: "get device descriptor (8)",
        });
        return Err(before);
    }
    report(EnumStep::GetDescriptor {
        address: 0,
        desc: Descriptor::Device,
        requested: 8,
        received: completion.transferred,
    });

    // SET_ADDRESS: the device moves to its assigned address.
    let mut buffer = [0u8; SETUP_BYTES];
    buffer.copy_from_slice(&setup_packet(
        BM_HOST_TO_DEVICE,
        REQ_SET_ADDRESS,
        u16::from(address),
        0,
        0,
    ));
    let completion = control_transfer(
        controller,
        0,
        &mut buffer,
        false,
        "set address",
        report,
        pump,
    )
    .ok_or(after)?;
    if completion.status != CompletionStatus::Completed {
        report(EnumStep::Failed { at: "set address" });
        return Err(after);
    }
    report(EnumStep::SetAddress {
        from: 0,
        to: address,
    });

    // GET_DESCRIPTOR device, the full 18 bytes, at the new address.
    let mut buffer = [0u8; SETUP_BYTES + 18];
    buffer[..SETUP_BYTES].copy_from_slice(&setup_packet(
        BM_DEVICE_TO_HOST,
        REQ_GET_DESCRIPTOR,
        DESC_DEVICE << 8,
        0,
        18,
    ));
    let completion = control_transfer(
        controller,
        address,
        &mut buffer,
        true,
        "get device descriptor (18)",
        report,
        pump,
    )
    .ok_or(after)?;
    if completion.status != CompletionStatus::Completed || completion.transferred < 18 {
        report(EnumStep::Failed {
            at: "get device descriptor (18)",
        });
        return Err(after);
    }
    report(EnumStep::GetDescriptor {
        address,
        desc: Descriptor::Device,
        requested: 18,
        received: completion.transferred,
    });
    let desc = &buffer[SETUP_BYTES..];
    let (class, max_packet, vendor, product, configurations) =
        (desc[4], desc[7], le16(desc, 8), le16(desc, 10), desc[17]);
    report(EnumStep::Device {
        address,
        class,
        max_packet,
        vendor,
        product,
        configurations,
    });

    // GET_DESCRIPTOR configuration, its 9-byte header, at the new address.
    let mut buffer = [0u8; SETUP_BYTES + 9];
    buffer[..SETUP_BYTES].copy_from_slice(&setup_packet(
        BM_DEVICE_TO_HOST,
        REQ_GET_DESCRIPTOR,
        DESC_CONFIG << 8,
        0,
        9,
    ));
    let completion = control_transfer(
        controller,
        address,
        &mut buffer,
        true,
        "get config descriptor",
        report,
        pump,
    )
    .ok_or(after)?;
    if completion.status != CompletionStatus::Completed || completion.transferred < 9 {
        report(EnumStep::Failed {
            at: "get config descriptor",
        });
        return Err(after);
    }
    report(EnumStep::GetDescriptor {
        address,
        desc: Descriptor::Config,
        requested: 9,
        received: completion.transferred,
    });
    let desc = &buffer[SETUP_BYTES..];
    let (total_len, interfaces, value) = (le16(desc, 2), desc[4], desc[5]);
    report(EnumStep::Config {
        address,
        total_len,
        interfaces,
        value,
    });

    // SET_CONFIGURATION with the configuration descriptor's value.
    let mut buffer = [0u8; SETUP_BYTES];
    buffer.copy_from_slice(&setup_packet(
        BM_HOST_TO_DEVICE,
        REQ_SET_CONFIGURATION,
        u16::from(value),
        0,
        0,
    ));
    let completion = control_transfer(
        controller,
        address,
        &mut buffer,
        false,
        "set configuration",
        report,
        pump,
    )
    .ok_or(after)?;
    if completion.status != CompletionStatus::Completed {
        report(EnumStep::Failed {
            at: "set configuration",
        });
        return Err(after);
    }
    // The device's endpoints are back at DATA0 (USB 2.0 §9.4.5): so are the host's.
    controller.reset_device_toggles(address);
    report(EnumStep::SetConfiguration {
        address,
        value: u16::from(value),
    });

    Ok(DeviceInfo {
        port,
        address,
        class,
        max_packet0: max_packet,
        vendor,
        product,
        configurations,
        config_value: value,
        config_total_len: total_len,
    })
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::hw::usb::uhci::sim::{Fault, Sim};
    use crate::hw::usb::uhci::td::Td;
    use crate::hw::usb::uhci::{Uhci, DATA_BYTES, ENTRY_TERMINATE, FRAME_LIST_ENTRIES, TD_SLOTS};

    const TDS_BUS: u32 = 0x0050_1000;
    const DATA_BUS: u32 = 0x0050_2000;

    /// The 8-byte device descriptor prefix the simulated device answers the first GET_DESCRIPTOR
    /// with.
    const DEVICE_8: [u8; 8] = [0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40];
    /// The full 18-byte device descriptor: vendor 0x1d6b, product 0x0001, one configuration.
    const DEVICE_18: [u8; 18] = [
        0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40, 0x6B, 0x1D, 0x01, 0x00, 0x02, 0x03, 0x01,
        0x02, 0x00, 0x01,
    ];
    /// The 9-byte configuration descriptor header: 0x20 bytes total, one interface, value 1.
    const CONFIG_9: [u8; 9] = [0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32];

    /// Build a UHCI register machine over a fresh simulated register file with the schedule
    /// attached (the frame list, the TD array, the staging buffer), and queue the device's
    /// responses for the three IN data stages of an enumeration. The schedule's arrays are
    /// leaked so the Sim's raw views of them stay valid (the Sim walks them by pointer, like
    /// the real controller walks bus memory).
    fn rig() -> (
        Sim,
        &'static mut [u32; FRAME_LIST_ENTRIES],
        &'static mut [Td; TD_SLOTS],
        &'static mut [u8; DATA_BYTES],
    ) {
        let mut sim = Sim::new(0xC000);
        let entries: &'static mut [u32; FRAME_LIST_ENTRIES] =
            Box::leak(Box::new([ENTRY_TERMINATE; FRAME_LIST_ENTRIES]));
        let tds: &'static mut [Td; TD_SLOTS] = Box::leak(Box::new([Td::default(); TD_SLOTS]));
        let data: &'static mut [u8; DATA_BYTES] = Box::leak(Box::new([0u8; DATA_BYTES]));
        sim.attach_schedule(entries, tds, TDS_BUS);
        sim.attach_data(data, DATA_BUS);
        sim.queue_response(&DEVICE_8);
        sim.queue_response(&DEVICE_18);
        sim.queue_response(&CONFIG_9);
        (sim, entries, tds, data)
    }

    /// The full enumeration over the simulated controller: the five control transfers go out in
    /// order (GET_DESCRIPTOR device 8 at address 0, SET_ADDRESS, GET_DESCRIPTOR device 18,
    /// GET_DESCRIPTOR config 9, SET_CONFIGURATION, all at the new address), each pinned byte for
    /// byte as bmRequestType/bRequest/wValue/wIndex/wLength; the device's IN responses are
    /// copied back (the reported device and config fields come out of them); and every step is
    /// reported in sequence.
    #[test]
    fn enumeration_pins_the_request_framing_the_copy_back_and_the_step_sequence() {
        let (mut sim, mut entries, mut tds, mut data) = rig();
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

        let mut steps: Vec<EnumStep> = Vec::new();
        let mut setups: Vec<[u8; 8]> = Vec::new();
        // The pump runs at least once per transfer; record the staged SETUP packet once per
        // transfer (no two consecutive requests are equal).
        let mut pump = |hc: &mut Uhci<'_, &mut Sim>| {
            let setup: [u8; 8] = hc.io_mut().staged(0, 8).try_into().unwrap();
            if setups.last() != Some(&setup) {
                setups.push(setup);
            }
            hc.io_mut().run_frame();
        };
        let info = enumerate_device(&mut uhci, 1, 7, &mut |step| steps.push(step), &mut pump)
            .expect("the simulated device answers every request");

        // The five SETUP packets, in order: bmRequestType, bRequest, wValue, wIndex, wLength.
        assert_eq!(
            setups,
            [
                [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x08, 0x00], /* GET_DESCRIPTOR device, 8,
                                                                   * addr 0 */
                [0x00, 0x05, 0x07, 0x00, 0x00, 0x00, 0x00, 0x00], // SET_ADDRESS 7
                [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00], /* GET_DESCRIPTOR device, 18,
                                                                   * addr 7 */
                [0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 0x09, 0x00], /* GET_DESCRIPTOR config, 9,
                                                                   * addr 7 */
                [0x00, 0x09, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00], // SET_CONFIGURATION 1
            ]
        );
        // The steps, in sequence; the device/config fields read out of the copied-back buffers.
        assert_eq!(
            steps,
            [
                EnumStep::GetDescriptor {
                    address: 0,
                    desc: Descriptor::Device,
                    requested: 8,
                    received: 8
                },
                EnumStep::SetAddress { from: 0, to: 7 },
                EnumStep::GetDescriptor {
                    address: 7,
                    desc: Descriptor::Device,
                    requested: 18,
                    received: 18
                },
                EnumStep::Device {
                    address: 7,
                    class: 0x00,
                    max_packet: 0x40,
                    vendor: 0x1D6B,
                    product: 0x0001,
                    configurations: 1
                },
                EnumStep::GetDescriptor {
                    address: 7,
                    desc: Descriptor::Config,
                    requested: 9,
                    received: 9
                },
                EnumStep::Config {
                    address: 7,
                    total_len: 0x20,
                    interfaces: 1,
                    value: 1
                },
                EnumStep::SetConfiguration {
                    address: 7,
                    value: 1
                },
            ]
        );
        assert_eq!(
            info,
            DeviceInfo {
                port: 1,
                address: 7,
                class: 0x00,
                max_packet0: 0x40,
                vendor: 0x1D6B,
                product: 0x0001,
                configurations: 1,
                config_value: 1,
                config_total_len: 0x20,
            }
        );
    }

    /// A step whose transfer does not complete cleanly aborts the enumeration at that step:
    /// the device stalls the SET_ADDRESS, the sequence stops there, and the failure is
    /// reported.
    #[test]
    fn a_failed_step_aborts_the_enumeration_and_is_reported() {
        let (mut sim, mut entries, mut tds, mut data) = rig();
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

        let mut steps: Vec<EnumStep> = Vec::new();
        let mut setups: Vec<[u8; 8]> = Vec::new();
        let mut calls = 0u32;
        let mut pump = |hc: &mut Uhci<'_, &mut Sim>| {
            calls += 1;
            if calls == 2 {
                // The SET_ADDRESS's first frame run stalls it (the first transfer's one pump
                // call comes before it).
                hc.io_mut().set_fault(Some(Fault::Stall));
            }
            let setup: [u8; 8] = hc.io_mut().staged(0, 8).try_into().unwrap();
            if setups.last() != Some(&setup) {
                setups.push(setup);
            }
            hc.io_mut().run_frame();
        };
        let info = enumerate_device(&mut uhci, 2, 3, &mut |step| steps.push(step), &mut pump);

        assert_eq!(
            info,
            Err(EnumFailed { address_sent: true }),
            "the stalled SET_ADDRESS aborts the enumeration, its address counted as taken"
        );
        assert_eq!(
            setups,
            [
                [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x08, 0x00],
                [0x00, 0x05, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00],
            ],
            "the sequence stops after the failed step"
        );
        assert_eq!(
            steps,
            [
                EnumStep::GetDescriptor {
                    address: 0,
                    desc: Descriptor::Device,
                    requested: 8,
                    received: 8
                },
                EnumStep::Failed { at: "set address" },
            ]
        );
    }

    /// The SETUP packet packs bmRequestType/bRequest/wValue/wIndex/wLength little-endian, and
    /// the steps print in the probe's style.
    #[test]
    fn the_setup_packet_and_the_step_reports() {
        assert_eq!(
            setup_packet(
                BM_DEVICE_TO_HOST,
                REQ_GET_DESCRIPTOR,
                0x0200,
                0x0000,
                0x0012
            ),
            [0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 0x12, 0x00]
        );
        assert_eq!(
            setup_packet(BM_HOST_TO_DEVICE, REQ_SET_ADDRESS, 0x0007, 0x0000, 0x0000),
            [0x00, 0x05, 0x07, 0x00, 0x00, 0x00, 0x00, 0x00]
        );
        assert_eq!(
            format!(
                "{}",
                EnumStep::GetDescriptor {
                    address: 0,
                    desc: Descriptor::Device,
                    requested: 8,
                    received: 8
                }
            ),
            "get device descriptor: 8/8 bytes, address 0"
        );
        assert_eq!(
            format!("{}", EnumStep::SetAddress { from: 0, to: 7 }),
            "set address 7"
        );
        assert_eq!(
            format!(
                "{}",
                EnumStep::Device {
                    address: 7,
                    class: 0x09,
                    max_packet: 0x40,
                    vendor: 0x1D6B,
                    product: 0x0001,
                    configurations: 1
                }
            ),
            "device class 09 1d6b:0001, max packet 64, 1 config(s), address 7"
        );
        assert_eq!(
            format!(
                "{}",
                EnumStep::Config {
                    address: 7,
                    total_len: 0x20,
                    interfaces: 1,
                    value: 1
                }
            ),
            "config 1: 32 bytes, 1 interface(s), address 7"
        );
        assert_eq!(
            format!(
                "{}",
                EnumStep::SetConfiguration {
                    address: 7,
                    value: 1
                }
            ),
            "set configuration 1, address 7"
        );
        assert_eq!(
            format!("{}", EnumStep::Failed { at: "set address" }),
            "failed at set address"
        );
        assert_eq!(Descriptor::Device.name(), "device");
        assert_eq!(Descriptor::Config.name(), "config");
    }
}
