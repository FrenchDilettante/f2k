//! USB mass storage, bulk-only transport (BOT) with the SCSI transparent command set — the
//! slice that turns an enumerated MSC interface (class 0x08 / subclass 0x06 / protocol 0x50)
//! into a [`crate::block::BlockDevice`].
//!
//! - this file: the SCSI commands the transparent command set carries (INQUIRY, READ CAPACITY(10),
//!   READ(10), WRITE(10), TEST UNIT READY, REQUEST SENSE) and the interface discovery
//!   ([`find_interface`]) that reads an enumerated device's configuration descriptor and finds its
//!   MSC interface's bulk endpoints.
//! - [`bot`]: the BOT framing (the 31-byte CBW and 13-byte CSW, byte-exact) and the transport's
//!   state machine — one command's CBW, data and CSW with the spec's stall handling, REQUEST SENSE
//!   after a failed command, and reset recovery when host and device fall out of step.
//! - [`sense`]: the SCSI sense data a failed command leaves, and the NT status it maps to.
//! - [`pipe`]: the [`BulkPipe`] seam a LUN runs its commands over (the host tests fake it) and its
//!   adapters over a [`super::HostController`] — straight over a controller at hand, or over a
//!   bound controller's registry slot.
//! - [`lun`]: the LUN itself — a [`crate::block::BlockDevice`] with 512-byte sectors, removable,
//!   over any [`BulkPipe`], with the SCSI-level retries (UNIT ATTENTION, becoming ready).
//! - `fake` (host tests): a scripted mass-storage device behind a [`BulkPipe`].
//! - `target` (on target): the discovery wiring that registers an enumerated MSC device's LUN in
//!   the block registry.

pub mod bot;
#[cfg(test)]
mod fake;
pub mod lun;
pub mod pipe;
pub mod sense;
#[cfg(target_arch = "x86")]
mod target;

pub use bot::Stage;
pub use pipe::BulkPipe;
#[cfg(target_arch = "x86")]
pub use target::{attach, block_devices};

use super::r#enum::{self, control_transfer};
use super::{CompletionStatus, HostController};

/// The CBWCB's size: the CDB padded to 16 bytes.
pub const CBWCB_LEN: usize = 16;

// --- The SCSI transparent command set ------------------------------------------------------------

/// TEST UNIT READY.
pub const OP_TEST_UNIT_READY: u8 = 0x00;
/// REQUEST SENSE.
pub const OP_REQUEST_SENSE: u8 = 0x03;
/// INQUIRY.
pub const OP_INQUIRY: u8 = 0x12;
/// READ CAPACITY(10).
pub const OP_READ_CAPACITY_10: u8 = 0x25;
/// READ(10).
pub const OP_READ_10: u8 = 0x28;
/// WRITE(10).
pub const OP_WRITE_10: u8 = 0x2A;

/// A CDB as the CBW carries it: zero-padded to 16 bytes, with its real length.
pub type Cdb = ([u8; CBWCB_LEN], u8);

/// Pad a CDB of `len` bytes into the CBWCB shape.
const fn cdb(bytes: [u8; 16], len: u8) -> Cdb {
    (bytes, len)
}

/// TEST UNIT READY: no data stage.
pub const fn cdb_test_unit_ready() -> Cdb {
    cdb(
        [
            OP_TEST_UNIT_READY,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ],
        6,
    )
}

/// REQUEST SENSE with `alloc_len` bytes of sense data allowed.
pub const fn cdb_request_sense(alloc_len: u8) -> Cdb {
    cdb(
        [
            OP_REQUEST_SENSE,
            0,
            0,
            0,
            alloc_len,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ],
        6,
    )
}

/// INQUIRY with `alloc_len` bytes of inquiry data allowed.
pub const fn cdb_inquiry(alloc_len: u8) -> Cdb {
    cdb(
        [
            OP_INQUIRY, 0, 0, 0, alloc_len, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
        6,
    )
}

/// READ CAPACITY(10): no parameters; the data stage is the 8-byte capacity.
pub const fn cdb_read_capacity_10() -> Cdb {
    cdb(
        [
            OP_READ_CAPACITY_10,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ],
        10,
    )
}

/// READ(10) of `count` sectors at `lba` (both big-endian in the CDB).
pub const fn cdb_read_10(lba: u64, count: u16) -> Cdb {
    let lba = (lba as u32).to_be_bytes();
    let count = count.to_be_bytes();
    cdb(
        [
            OP_READ_10, 0, lba[0], lba[1], lba[2], lba[3], 0, count[0], count[1], 0, 0, 0, 0, 0, 0,
            0,
        ],
        10,
    )
}

/// WRITE(10) of `count` sectors at `lba`.
pub const fn cdb_write_10(lba: u64, count: u16) -> Cdb {
    let lba = (lba as u32).to_be_bytes();
    let count = count.to_be_bytes();
    cdb(
        [
            OP_WRITE_10,
            0,
            lba[0],
            lba[1],
            lba[2],
            lba[3],
            0,
            count[0],
            count[1],
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ],
        10,
    )
}

/// The INQUIRY data's peripheral device type: 0x00 is a direct-access block device (a disk).
pub const INQUIRY_DIRECT_ACCESS: u8 = 0x00;
// --- The MSC interface discovery ----------------------------------------------------------------

/// The mass-storage interface class.
pub const MSC_INTERFACE_CLASS: u8 = 0x08;
/// The SCSI transparent command set subclass.
pub const MSC_SUBCLASS_SCSI: u8 = 0x06;
/// The bulk-only transport protocol.
pub const MSC_PROTOCOL_BOT: u8 = 0x50;

/// An enumerated device's MSC interface: its number and its two bulk endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MscInterface {
    /// bInterfaceNumber.
    pub number: u8,
    /// The bulk-OUT endpoint's address (bit 7 clear).
    pub ep_out: u8,
    /// The bulk-IN endpoint's address (bit 7 set).
    pub ep_in: u8,
    /// The bulk endpoints' maximum packet size.
    pub max_packet: u16,
}

/// How much of a configuration descriptor [`find_interface`] reads: the first interfaces and
/// their endpoints sit well inside this.
const CONFIG_READ: usize = 512;

/// Read the device at `address`'s configuration descriptor and find its mass-storage interface
/// (class 0x08, subclass 0x06, protocol 0x50) with two bulk endpoints. None when the
/// configuration cannot be read, carries no such interface, or the interface has no bulk
/// endpoint pair.
pub fn find_interface<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    config_total_len: u16,
    pump: &mut dyn FnMut(&mut HC),
) -> Option<MscInterface> {
    let read = (config_total_len as usize).min(CONFIG_READ);
    if read < 9 + 9 + 7 + 7 {
        return None;
    }
    // The transfer's buffer is sized to exactly the read: the control DATA stage asks for
    // wLength bytes, and the device answers with no more.
    let mut buffer = [0u8; SETUP_BYTES + CONFIG_READ];
    let want = read as u16;
    buffer[..SETUP_BYTES].copy_from_slice(&r#enum::setup_packet(
        r#enum::BM_DEVICE_TO_HOST,
        r#enum::REQ_GET_DESCRIPTOR,
        r#enum::DESC_CONFIG << 8,
        0,
        want,
    ));
    let completion = control_transfer(
        controller,
        address,
        &mut buffer[..SETUP_BYTES + read],
        true,
        "get config descriptor",
        &mut |_| {},
        pump,
    )?;
    if completion.status != CompletionStatus::Completed
        || completion.transferred < 9
        || completion.transferred as usize > read
    {
        return None;
    }
    let got = completion.transferred as usize;
    let desc = &buffer[SETUP_BYTES..SETUP_BYTES + got];
    parse_msc_interface(desc)
}

/// Walk a configuration descriptor's TLV chain: the interface descriptors (type 0x04) mark
/// the current interface, and the endpoint descriptors (type 0x05) under an MSC one
/// contribute their bulk endpoints. The first MSC interface with a bulk-OUT and a bulk-IN
/// endpoint wins.
pub(crate) fn parse_msc_interface(desc: &[u8]) -> Option<MscInterface> {
    // The configuration descriptor's own 9-byte header, then the TLV chain.
    if desc.len() < 9 || desc[0] != 9 || desc[1] != 0x02 {
        return None;
    }
    // The interface being walked, and the first complete MSC one seen (both bulk endpoints).
    let mut current: Option<MscInterface> = None;
    let mut complete: Option<MscInterface> = None;
    let mut index = 9;
    while index + 2 <= desc.len() {
        let len = desc[index] as usize;
        let kind = desc[index + 1];
        if len < 2 || index + len > desc.len() {
            break;
        }
        match kind {
            0x04 if len >= 9 => {
                // A new interface starts: the accumulator resets, so a second MSC interface
                // cannot merge its endpoints into the first one's.
                if complete.is_none()
                    && current
                        .as_ref()
                        .is_some_and(|i| i.ep_out != 0 && i.ep_in != 0)
                {
                    complete = current.take();
                }
                current = if desc[index + 5] == MSC_INTERFACE_CLASS
                    && desc[index + 6] == MSC_SUBCLASS_SCSI
                    && desc[index + 7] == MSC_PROTOCOL_BOT
                {
                    Some(MscInterface {
                        number: desc[index + 2],
                        ep_out: 0,
                        ep_in: 0,
                        max_packet: 0,
                    })
                } else {
                    None
                };
            }
            0x05 if len >= 7 => {
                if let Some(interface) = current.as_mut() {
                    let ep_address = desc[index + 2];
                    let attributes = desc[index + 3];
                    let max_packet = u16::from_le_bytes([desc[index + 4], desc[index + 5]]);
                    if attributes & 0x03 == 0x02 {
                        // A bulk endpoint.
                        if ep_address & 0x80 != 0 {
                            interface.ep_in = ep_address;
                        } else {
                            interface.ep_out = ep_address;
                        }
                        interface.max_packet = interface.max_packet.max(max_packet);
                    }
                }
            }
            _ => {}
        }
        index += len;
    }
    if complete.is_none()
        && current
            .as_ref()
            .is_some_and(|i| i.ep_out != 0 && i.ep_in != 0)
    {
        complete = current;
    }
    complete
}

use super::uhci::transfer::SETUP_BYTES;

#[cfg(test)]
mod tests {
    use super::*;

    /// The SCSI CDBs pack their opcodes and parameters where the device reads them: big-endian
    /// LBA and count in READ(10)/WRITE(10), the allocation length in INQUIRY/REQUEST SENSE.
    #[test]
    fn the_scsi_cdbs_are_byte_exact() {
        let (cdb, len) = cdb_test_unit_ready();
        assert_eq!(len, 6);
        assert_eq!(&cdb[..6], &[0x00, 0, 0, 0, 0, 0]);
        assert!(cdb[6..].iter().all(|&b| b == 0));

        let (cdb, len) = cdb_request_sense(18);
        assert_eq!(len, 6);
        assert_eq!(&cdb[..6], &[0x03, 0, 0, 0, 18, 0]);

        let (cdb, len) = cdb_inquiry(36);
        assert_eq!(len, 6);
        assert_eq!(&cdb[..6], &[0x12, 0, 0, 0, 36, 0]);

        let (cdb, len) = cdb_read_capacity_10();
        assert_eq!(len, 10);
        assert_eq!(&cdb[..10], &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

        let (cdb, len) = cdb_read_10(0xFFFF_FFFF, 0x0102);
        assert_eq!(len, 10);
        assert_eq!(
            &cdb[..10],
            &[0x28, 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x01, 0x02, 0x00]
        );

        let (cdb, len) = cdb_write_10(0, 1);
        assert_eq!(len, 10);
        assert_eq!(
            &cdb[..10],
            &[0x2A, 0x00, 0, 0, 0, 0, 0x00, 0x00, 0x01, 0x00]
        );
    }

    /// The configuration descriptor parser finds the MSC interface's bulk endpoints and skips
    /// other interfaces and non-bulk endpoints; a non-MSC configuration yields nothing.
    #[test]
    fn the_interface_parser_finds_the_msc_bulk_endpoints() {
        // Config(9) + MSC interface(9) + bulk OUT(7) + bulk IN(7) + a HID interface(9) +
        // its interrupt endpoint(7), the MSC one first.
        let mut desc = Vec::new();
        desc.extend_from_slice(&[0x09, 0x02, 0x40, 0x00, 0x02, 0x01, 0x00, 0x80, 0x32]);
        desc.extend_from_slice(&[0x09, 0x04, 0x00, 0x00, 0x02, 0x08, 0x06, 0x50, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x01, 0x02, 0x40, 0x00, 0x00]); // bulk OUT 1, 64
        desc.extend_from_slice(&[0x07, 0x05, 0x81, 0x02, 0x40, 0x00, 0x00]); // bulk IN 1, 64
        desc.extend_from_slice(&[0x09, 0x04, 0x01, 0x00, 0x01, 0x03, 0x01, 0x01, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x82, 0x03, 0x08, 0x00, 0x01]); // interrupt IN 2
        assert_eq!(
            parse_msc_interface(&desc),
            Some(MscInterface {
                number: 0,
                ep_out: 0x01,
                ep_in: 0x81,
                max_packet: 64
            })
        );

        // An MSC interface whose endpoints are not both bulk yields nothing.
        let mut desc = Vec::new();
        desc.extend_from_slice(&[0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32]);
        desc.extend_from_slice(&[0x09, 0x04, 0x00, 0x00, 0x01, 0x08, 0x06, 0x50, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x81, 0x03, 0x08, 0x00, 0x01]); // interrupt only
        assert_eq!(parse_msc_interface(&desc), None);

        // No MSC interface at all.
        let mut desc = Vec::new();
        desc.extend_from_slice(&[0x09, 0x02, 0x19, 0x00, 0x01, 0x01, 0x00, 0xA0, 0x32]);
        desc.extend_from_slice(&[0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x01, 0x01, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x81, 0x03, 0x08, 0x00, 0x01]);
        assert_eq!(parse_msc_interface(&desc), None);
    }

    /// [`find_interface`] over the simulated controller: the full configuration descriptor is
    /// read with one control transfer (the SETUP packet pinned) and the MSC interface's bulk
    /// endpoints come out of it; a non-MSC configuration yields None.
    #[test]
    fn find_interface_reads_the_config_descriptor_over_the_control_seam() {
        use crate::hw::usb::uhci::sim::Sim;
        use crate::hw::usb::uhci::td::Td;
        use crate::hw::usb::uhci::Uhci;
        use crate::hw::usb::uhci::{DATA_BYTES, ENTRY_TERMINATE, FRAME_LIST_ENTRIES, TD_SLOTS};

        const TDS_BUS: u32 = 0x0050_1000;
        const DATA_BUS: u32 = 0x0050_2000;
        // QEMU's usb-storage configuration descriptor: 32 bytes, one MSC interface (class
        // 0x08/0x06/0x50) with a bulk-IN 0x81 and a bulk-OUT 0x02 endpoint, 64-byte packets.
        const MSC_CONFIG: [u8; 32] = [
            0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32, // configuration
            0x09, 0x04, 0x00, 0x00, 0x02, 0x08, 0x06, 0x50, 0x00, // interface
            0x07, 0x05, 0x81, 0x02, 0x40, 0x00, 0x00, // bulk IN 1
            0x07, 0x05, 0x02, 0x02, 0x40, 0x00, 0x00, // bulk OUT 2
        ];
        // A HID configuration: class 0x03, an interrupt endpoint only.
        const HID_CONFIG: [u8; 25] = [
            0x09, 0x02, 0x19, 0x00, 0x01, 0x01, 0x00, 0xA0, 0x32, // configuration
            0x09, 0x04, 0x00, 0x00, 0x01, 0x03, 0x01, 0x01, 0x00, // HID interface
            0x07, 0x05, 0x81, 0x03, 0x08, 0x00, 0x01, // interrupt IN 1
        ];

        fn rig(
            config: &[u8],
        ) -> (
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
            sim.queue_response(config);
            (sim, entries, tds, data)
        }

        let (mut sim, mut entries, mut tds, mut data) = rig(&MSC_CONFIG);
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
        let mut setups = Vec::new();
        let mut pump = |hc: &mut Uhci<'_, &mut Sim>| {
            let setup: [u8; 8] = hc.io_mut().staged(0, 8).try_into().unwrap();
            if setups.last() != Some(&setup) {
                setups.push(setup);
            }
            hc.io_mut().run_frame();
        };
        let found = find_interface(&mut uhci, 1, MSC_CONFIG.len() as u16, &mut pump)
            .expect("the MSC interface is found");
        assert_eq!(
            found,
            MscInterface {
                number: 0,
                ep_out: 0x02,
                ep_in: 0x81,
                max_packet: 64
            }
        );
        // One control transfer: GET_DESCRIPTOR configuration, the device's 32 bytes asked.
        assert_eq!(setups, [[0x80, 0x06, 0x00, 0x02, 0x00, 0x00, 0x20, 0x00]]);

        let (mut sim, mut entries, mut tds, mut data) = rig(&HID_CONFIG);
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
        assert_eq!(
            find_interface(
                &mut uhci,
                1,
                HID_CONFIG.len() as u16,
                &mut |hc: &mut Uhci<'_, &mut Sim>| {
                    hc.io_mut().run_frame();
                }
            ),
            None,
            "a HID configuration has no MSC interface"
        );
    }

    /// Two MSC interfaces in one configuration do not merge: the first interface (bulk-IN
    /// only, incomplete) is skipped and the first COMPLETE one (both bulk endpoints) wins; a
    /// configuration header that is not 9 bytes of type 0x02 is refused outright.
    #[test]
    fn the_interface_parser_takes_the_first_complete_msc_interface() {
        // Config(9) + MSC interface 0 with only a bulk IN + MSC interface 1 with both endpoints.
        let mut desc = Vec::new();
        desc.extend_from_slice(&[0x09, 0x02, 0x40, 0x00, 0x02, 0x01, 0x00, 0x80, 0x32]);
        desc.extend_from_slice(&[0x09, 0x04, 0x00, 0x00, 0x01, 0x08, 0x06, 0x50, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x81, 0x02, 0x40, 0x00, 0x00]); // bulk IN only
        desc.extend_from_slice(&[0x09, 0x04, 0x01, 0x00, 0x02, 0x08, 0x06, 0x50, 0x00]);
        desc.extend_from_slice(&[0x07, 0x05, 0x03, 0x02, 0x40, 0x00, 0x00]); // bulk OUT 3
        desc.extend_from_slice(&[0x07, 0x05, 0x83, 0x02, 0x40, 0x00, 0x00]); // bulk IN 3
        assert_eq!(
            parse_msc_interface(&desc),
            Some(MscInterface {
                number: 1,
                ep_out: 0x03,
                ep_in: 0x83,
                max_packet: 64
            }),
            "the first interface was incomplete; the second is the first complete one"
        );

        // A truncated/garbage header yields nothing.
        assert_eq!(parse_msc_interface(&[]), None);
        assert_eq!(parse_msc_interface(&[0x08, 0x02]), None);
        let mut bad = Vec::new();
        bad.extend_from_slice(&[0x09, 0x03, 0x20, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32]);
        bad.extend_from_slice(&[0x09, 0x04, 0x00, 0x00, 0x02, 0x08, 0x06, 0x50, 0x00]);
        bad.extend_from_slice(&[0x07, 0x05, 0x01, 0x02, 0x40, 0x00, 0x00]);
        bad.extend_from_slice(&[0x07, 0x05, 0x81, 0x02, 0x40, 0x00, 0x00]);
        assert_eq!(
            parse_msc_interface(&bad),
            None,
            "descriptor type 0x03 is not a configuration"
        );
    }
}
