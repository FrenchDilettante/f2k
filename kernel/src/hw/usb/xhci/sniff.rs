//! The configuration-descriptor sniff: the endpoint descriptors a control read of a configuration
//! descriptor carries, parsed out of the data stage as it passes through the staging buffer.
//!
//! The enumeration path reads only the configuration descriptor's 9-byte header before
//! SET_CONFIGURATION; the class drivers read the whole descriptor afterwards, when the device is
//! configured. The xHCI driver cannot know a bulk endpoint's maximum packet size until that read
//! passes through, so it sniffs the endpoint descriptors out of every configuration-descriptor
//! data stage and configures a bulk endpoint (the configure-endpoint command) when its first
//! transfer arrives — never earlier, so an endpoint is never configured on a device that is not
//! configured yet. Interrupt endpoints are recorded too, but refused at submission until the
//! interrupt work lands (their polling interval is not programmed yet).

/// One endpoint descriptor sniffed out of a configuration descriptor's data stage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SniffedEndpoint {
    /// The USB endpoint address (bit 7 set for an IN endpoint).
    pub address: u8,
    /// The endpoint's transfer type (bmAttributes bits 1:0): 2 bulk, 3 interrupt.
    pub kind: u8,
    /// The maximum packet size (wMaxPacketSize).
    pub max_packet: u16,
}

/// The bulk transfer type (bmAttributes bits 1:0 = 2).
pub const KIND_BULK: u8 = 2;
/// The interrupt transfer type (bmAttributes bits 1:0 = 3).
pub const KIND_INTERRUPT: u8 = 3;

/// The endpoint descriptor's type byte (bDescriptorType 5).
const DESC_ENDPOINT: u8 = 5;

/// Parse the endpoint descriptors out of a configuration descriptor's data stage `desc` into
/// `out`, returning how many were written. Only bulk and interrupt endpoints are recorded (the
/// types this driver runs transfers on); an address already in `out` is not recorded twice, and
/// the walk stops at the first malformed or truncated descriptor. A buffer that does not start
/// with the configuration descriptor's own 9-byte header yields nothing.
pub fn parse_endpoints(desc: &[u8], out: &mut [SniffedEndpoint]) -> usize {
    if desc.len() < 9 || desc[0] != 9 || desc[1] != 0x02 {
        return 0;
    }
    let mut count = 0;
    let mut index = 9;
    while index + 2 <= desc.len() {
        let len = desc[index] as usize;
        let kind = desc[index + 1];
        if len < 2 || index + len > desc.len() {
            break;
        }
        if kind == DESC_ENDPOINT && len >= 7 {
            let address = desc[index + 2];
            let transfer = desc[index + 3] & 0x3;
            if transfer == KIND_BULK || transfer == KIND_INTERRUPT {
                let max_packet = u16::from_le_bytes([desc[index + 4], desc[index + 5]]);
                let seen = out[..count].iter().any(|ep| ep.address == address);
                if !seen && count < out.len() {
                    out[count] = SniffedEndpoint {
                        address,
                        kind: transfer,
                        max_packet,
                    };
                    count += 1;
                }
            }
        }
        index += len;
    }
    count
}

#[cfg(test)]
pub(crate) mod fixtures {
    //! The configuration descriptors the xHCI host tests share.

    /// A SuperSpeed mass-storage configuration descriptor: the 9-byte header (44 bytes total, one
    /// interface, value 1), the interface descriptor (class 0x08/0x06/0x50, two endpoints), the
    /// bulk-OUT endpoint (address 0x01, 1024-byte packets) with its SuperSpeed companion, and the
    /// bulk-IN endpoint (address 0x82) with its companion.
    pub(crate) const MSC_CONFIG: [u8; 44] = [
        0x09, 0x02, 0x2C, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32, // configuration
        0x09, 0x04, 0x00, 0x00, 0x02, 0x08, 0x06, 0x50, 0x00, // interface
        0x07, 0x05, 0x01, 0x02, 0x00, 0x04, 0x00, // endpoint OUT 0x01, bulk, 1024
        0x06, 0x30, 0x00, 0x00, 0x00, 0x00, // SuperSpeed companion
        0x07, 0x05, 0x82, 0x02, 0x00, 0x04, 0x00, // endpoint IN 0x82, bulk, 1024
        0x06, 0x30, 0x00, 0x00, 0x00, 0x00, // SuperSpeed companion
    ];

    /// A HID boot-keyboard configuration descriptor: the 9-byte header (25 bytes total, one
    /// interface, value 1), the interface descriptor (class 0x03, boot protocol), and the
    /// interrupt-IN endpoint (address 0x81, 8-byte packets, bInterval 10).
    pub(crate) const HID_CONFIG: [u8; 25] = [
        0x09, 0x02, 0x19, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32, // configuration
        0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x01, 0x01, 0x00, // interface (HID)
        0x07, 0x05, 0x81, 0x03, 0x08, 0x00, 0x0A, // endpoint IN 0x81, interrupt, 8
    ];
}

#[cfg(test)]
mod tests {
    use super::fixtures::{HID_CONFIG, MSC_CONFIG};
    use super::*;

    /// The endpoint descriptors are parsed out of the TLV chain, companions and interface
    /// descriptors skipped, each with its address, transfer type and maximum packet size.
    #[test]
    fn the_endpoint_descriptors_are_parsed_out_of_the_chain() {
        let mut out = [SniffedEndpoint {
            address: 0,
            kind: 0,
            max_packet: 0,
        }; 4];
        let count = parse_endpoints(&MSC_CONFIG, &mut out);
        assert_eq!(count, 2);
        assert_eq!(
            out[..count],
            [
                SniffedEndpoint {
                    address: 0x01,
                    kind: KIND_BULK,
                    max_packet: 1024,
                },
                SniffedEndpoint {
                    address: 0x82,
                    kind: KIND_BULK,
                    max_packet: 1024,
                },
            ]
        );
    }

    /// A buffer that is not a configuration descriptor's data stage yields nothing: too short, or
    /// not starting with the 9-byte configuration header.
    #[test]
    fn a_non_configuration_buffer_yields_nothing() {
        let mut out = [SniffedEndpoint {
            address: 0,
            kind: 0,
            max_packet: 0,
        }; 4];
        assert_eq!(parse_endpoints(&MSC_CONFIG[..8], &mut out), 0, "too short");
        let mut device = [0u8; 18];
        device[0] = 18;
        device[1] = 0x01;
        assert_eq!(parse_endpoints(&device, &mut out), 0, "a device descriptor");
        let mut header = [0u8; 9];
        header[0] = 9;
        header[1] = 0x02;
        assert_eq!(parse_endpoints(&header, &mut out), 0, "the header alone");
    }

    /// The walk stops at a truncated or malformed descriptor instead of running past the buffer,
    /// and an interrupt endpoint is recorded with its own transfer type.
    #[test]
    fn the_walk_stops_at_a_truncated_descriptor_and_keeps_interrupt_endpoints() {
        // The bulk-OUT endpoint's descriptor cut to 4 bytes: the walk stops there, before the
        // bulk-IN endpoint.
        let mut out = [SniffedEndpoint {
            address: 0,
            kind: 0,
            max_packet: 0,
        }; 4];
        assert_eq!(parse_endpoints(&MSC_CONFIG[..26], &mut out), 1);
        assert_eq!(out[0].address, 0x01);

        // An interrupt-IN endpoint (a HID keyboard's): address 0x81, type 3, 8-byte packets.
        let count = parse_endpoints(&HID_CONFIG, &mut out);
        assert_eq!(count, 1);
        assert_eq!(
            out[0],
            SniffedEndpoint {
                address: 0x81,
                kind: KIND_INTERRUPT,
                max_packet: 8,
            }
        );
    }

    /// An address already recorded is not recorded twice, and the output slice's capacity bounds
    /// the count.
    #[test]
    fn duplicates_are_skipped_and_the_capacity_bounds_the_count() {
        let mut out = [SniffedEndpoint {
            address: 0,
            kind: 0,
            max_packet: 0,
        }; 4];
        // The same endpoint descriptor twice in one chain: recorded once.
        let mut chain = [0u8; 9 + 7 + 7];
        chain[..9].copy_from_slice(&MSC_CONFIG[..9]);
        chain[9..16].copy_from_slice(&MSC_CONFIG[18..25]);
        chain[16..23].copy_from_slice(&MSC_CONFIG[18..25]);
        let count = parse_endpoints(&chain, &mut out);
        assert_eq!(count, 1, "the repeated address is recorded once");
        assert_eq!(out[0].address, 0x01);

        let mut one = [SniffedEndpoint {
            address: 0,
            kind: 0,
            max_packet: 0,
        }; 1];
        assert_eq!(
            parse_endpoints(&MSC_CONFIG, &mut one),
            1,
            "capacity bounds the count"
        );
    }
}
