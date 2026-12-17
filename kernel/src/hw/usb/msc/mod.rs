//! USB mass storage, bulk-only transport (BOT) with the SCSI transparent command set — the
//! slice that turns an enumerated MSC interface (class 0x08 / subclass 0x06 / protocol 0x50)
//! into a [`crate::block::BlockDevice`].
//!
//! - this file: the BOT framing (the 31-byte CBW and 13-byte CSW, byte-exact) and the SCSI commands
//!   the transparent command set carries (INQUIRY, READ CAPACITY(10), READ(10), WRITE(10), TEST
//!   UNIT READY, REQUEST SENSE), the [`BulkPipe`] seam a LUN runs its commands over (the host tests
//!   fake it; the target's adapter drives a [`super::HostController`]'s bulk endpoints through it),
//!   one command's BOT transaction ([`run_command`]), and the interface discovery
//!   ([`find_interface`]) that reads an enumerated device's configuration descriptor and finds its
//!   MSC interface's bulk endpoints.
//! - [`lun`]: the LUN itself — a [`crate::block::BlockDevice`] with 512-byte sectors, removable,
//!   over any [`BulkPipe`].
//! - `target` (on target): the pipe over the bound controllers' bulk endpoints, and the discovery
//!   wiring that registers an enumerated MSC device's LUN in the block registry.

pub mod lun;
#[cfg(target_arch = "x86")]
mod target;

#[cfg(target_arch = "x86")]
pub use target::{attach, block_devices};

use super::r#enum::{self, control_transfer};
use super::{Completion, CompletionStatus, HostController, Transfer, Urb};
use crate::status::{NtStatus, STATUS_IO_DEVICE_ERROR, STATUS_NO_SUCH_DEVICE};

// --- The BOT framing ----------------------------------------------------------------------------

/// The command block wrapper's length: 31 bytes.
pub const CBW_LEN: usize = 31;
/// The command status wrapper's length: 13 bytes.
pub const CSW_LEN: usize = 13;
/// The CBW's signature, as the packet's first four bytes are ("USBC", little-endian on the wire).
pub const CBW_SIGNATURE: u32 = 0x4342_5355;
/// The CSW's signature ("USBS").
pub const CSW_SIGNATURE: u32 = 0x5342_5355;
/// The CBWCB's size: the CDB padded to 16 bytes.
pub const CBWCB_LEN: usize = 16;
/// The CBW's flags byte, bit 7: the data stage is device-to-host (bulk IN).
pub const CBW_FLAG_DATA_IN: u8 = 1 << 7;

/// A command block wrapper: the 31-byte packet the host sends on the bulk-OUT endpoint to
/// start one command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cbw {
    /// The tag the CSW echoes back.
    pub tag: u32,
    /// The data stage's length in bytes (0 for a command with no data stage).
    pub data_len: u32,
    /// Whether the data stage runs device-to-host.
    pub data_in: bool,
    /// The logical unit number within the device (0 for the single LUN the tests attach).
    pub lun: u8,
    /// The command descriptor block, zero-padded to 16 bytes.
    pub cdb: [u8; CBWCB_LEN],
    /// The CDB's length in bytes (6 or 10 for the commands this slice sends).
    pub cdb_len: u8,
}

impl Cbw {
    /// The CBW as its 31 bytes on the wire: signature, tag, data length, flags, LUN, CDB
    /// length, the CDB — every field little-endian where multi-byte.
    pub fn to_bytes(self) -> [u8; CBW_LEN] {
        let mut bytes = [0u8; CBW_LEN];
        bytes[0..4].copy_from_slice(&CBW_SIGNATURE.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.tag.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.data_len.to_le_bytes());
        bytes[12] = if self.data_in { CBW_FLAG_DATA_IN } else { 0 };
        bytes[13] = self.lun;
        bytes[14] = self.cdb_len;
        bytes[15..15 + CBWCB_LEN].copy_from_slice(&self.cdb);
        bytes
    }
}

/// A command status wrapper: the 13-byte packet the device answers with on the bulk-IN
/// endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Csw {
    /// The tag, echoed from the CBW.
    pub tag: u32,
    /// The data stage's residue: requested length minus actually moved.
    pub residue: u32,
    /// The command's status: [`CSW_STATUS_GOOD`], [`CSW_STATUS_FAILED`] or
    /// [`CSW_STATUS_PHASE_ERROR`].
    pub status: u8,
}

/// The CSW's status byte: the command succeeded.
pub const CSW_STATUS_GOOD: u8 = 0;
/// The CSW's status byte: the command failed (REQUEST SENSE carries why).
pub const CSW_STATUS_FAILED: u8 = 1;
/// The CSW's status byte: the device wants a different phase than the CBW asked for.
pub const CSW_STATUS_PHASE_ERROR: u8 = 2;

impl Csw {
    /// Parse a CSW out of its 13 bytes. None when the buffer is short or the signature is not
    /// the CSW's.
    pub fn from_bytes(bytes: &[u8]) -> Option<Csw> {
        if bytes.len() < CSW_LEN
            || u32::from_le_bytes(bytes[0..4].try_into().ok()?) != CSW_SIGNATURE
        {
            return None;
        }
        Some(Csw {
            tag: u32::from_le_bytes(bytes[4..8].try_into().ok()?),
            residue: u32::from_le_bytes(bytes[8..12].try_into().ok()?),
            status: bytes[12],
        })
    }
}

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
/// The sense data's size REQUEST SENSE asks for.
pub const SENSE_LEN: usize = 18;

// --- The bulk pipe seam --------------------------------------------------------------------------

/// Why a bulk transfer could not run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PipeError {
    /// The device stalled the endpoint.
    Stalled,
    /// The transfer failed (timeout, CRC, babble) or never completed.
    Error,
    /// The pipe has no controller to run it on (or refused the submission).
    Unavailable,
}

impl PipeError {
    /// The NT status a failed transfer surfaces as.
    pub const fn status(self) -> NtStatus {
        match self {
            PipeError::Stalled | PipeError::Error => STATUS_IO_DEVICE_ERROR,
            PipeError::Unavailable => STATUS_NO_SUCH_DEVICE,
        }
    }
}

/// The bulk pipe a LUN runs its BOT transactions over: the bulk-OUT endpoint sends the CBW
/// (and a WRITE's data), the bulk-IN one receives the data stage and the CSW. The host tests
/// fake the pipe with an in-memory disk behind it; the target's adapter
/// ([`target::RegistryPipe`]) drives a bound controller's bulk endpoints.
pub trait BulkPipe {
    /// The largest single bulk transfer the pipe moves (its staging buffer's size). Data
    /// stages are chunked to this.
    fn max_transfer(&self) -> usize;

    /// Send `data` on the bulk-OUT endpoint `ep`. Err when the transfer failed.
    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError>;

    /// Receive into `buffer` on the bulk-IN endpoint `ep`, returning how many bytes moved.
    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError>;
}

impl<P: BulkPipe + ?Sized> BulkPipe for &mut P {
    fn max_transfer(&self) -> usize {
        (**self).max_transfer()
    }

    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError> {
        (**self).bulk_out(ep, data)
    }

    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError> {
        (**self).bulk_in(ep, buffer)
    }
}

/// A command's data stage: received from the device, or sent to it.
pub enum Stage<'a> {
    /// Device to host: fill the buffer.
    In(&'a mut [u8]),
    /// Host to device: send the buffer's contents.
    Out(&'a [u8]),
}

// --- One BOT transaction ------------------------------------------------------------------------

/// Run one command over the pipe: CBW on bulk-OUT, the optional data stage, CSW on bulk-IN. On
/// success the CSW's residue. On a failed CSW the REQUEST SENSE command goes out before the
/// error returns (the sense data says why the command failed; the status maps it). Err on any
/// transport failure, a malformed CSW, or a short data stage.
pub fn run_command<P: BulkPipe + ?Sized>(
    pipe: &mut P,
    ep_out: u8,
    ep_in: u8,
    tag: u32,
    cdb: &Cdb,
    stage: Option<Stage<'_>>,
) -> Result<u32, NtStatus> {
    run_command_inner(pipe, ep_out, ep_in, tag, cdb, stage, true)
}

/// The transaction itself; `allow_sense` is false for the REQUEST SENSE a failed CSW draws, so
/// a failing sense fetch cannot recurse.
fn run_command_inner<P: BulkPipe + ?Sized>(
    pipe: &mut P,
    ep_out: u8,
    ep_in: u8,
    tag: u32,
    cdb: &Cdb,
    stage: Option<Stage<'_>>,
    allow_sense: bool,
) -> Result<u32, NtStatus> {
    let (data_in, data_len) = match &stage {
        Some(Stage::In(data)) => (true, data.len() as u32),
        Some(Stage::Out(data)) => (false, data.len() as u32),
        None => (false, 0),
    };
    let cbw = Cbw {
        tag,
        data_len,
        data_in,
        lun: 0,
        cdb: cdb.0,
        cdb_len: cdb.1,
    };
    pipe.bulk_out(ep_out, &cbw.to_bytes())
        .map_err(PipeError::status)?;
    match stage {
        Some(Stage::In(data)) => {
            let want = data.len();
            let moved = pipe.bulk_in(ep_in, data).map_err(PipeError::status)?;
            if moved as usize != want {
                return Err(STATUS_IO_DEVICE_ERROR);
            }
        }
        Some(Stage::Out(data)) => {
            let moved = pipe.bulk_out(ep_out, data).map_err(PipeError::status)?;
            if moved as usize != data.len() {
                return Err(STATUS_IO_DEVICE_ERROR);
            }
        }
        None => {}
    }
    let mut csw_bytes = [0u8; CSW_LEN];
    let moved = pipe
        .bulk_in(ep_in, &mut csw_bytes)
        .map_err(PipeError::status)?;
    if moved as usize != CSW_LEN {
        return Err(STATUS_IO_DEVICE_ERROR);
    }
    let csw = Csw::from_bytes(&csw_bytes).ok_or(STATUS_IO_DEVICE_ERROR)?;
    if csw.tag != tag {
        return Err(STATUS_IO_DEVICE_ERROR);
    }
    match csw.status {
        CSW_STATUS_GOOD => Ok(csw.residue),
        CSW_STATUS_FAILED => {
            // Fetch the sense data (best effort — the failure stands either way), then fail.
            if allow_sense {
                let mut sense = [0u8; SENSE_LEN];
                let _ = run_command_inner(
                    pipe,
                    ep_out,
                    ep_in,
                    tag.wrapping_add(1),
                    &cdb_request_sense(SENSE_LEN as u8),
                    Some(Stage::In(&mut sense)),
                    false,
                );
            }
            Err(STATUS_IO_DEVICE_ERROR)
        }
        _ => Err(STATUS_IO_DEVICE_ERROR),
    }
}

// --- The bulk transfer over a host controller (the target pipes' engine) -----------------------

/// How many times a bulk transfer polls for its completion (pumping between polls) before
/// giving up: the same bound the control seam uses.
const MAX_POLLS: u32 = 1_000_000;

/// Run one bulk-OUT transfer over a [`HostController`]: submit the URB on `endpoint` and poll
/// (running `pump` between polls) until the completion is reported. Err when the submission was
/// refused, the completion never came, or the device stalled/failed.
pub(crate) fn bulk_out<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    endpoint: u8,
    data: &[u8],
    pump: &mut dyn FnMut(&mut HC),
) -> Result<Completion, PipeError> {
    let urb = Urb {
        address,
        endpoint,
        transfer: Transfer::Out(data),
    };
    controller
        .submit(&urb)
        .map_err(|_| PipeError::Unavailable)?;
    poll(controller, &mut [], pump)
}

/// Run one bulk-IN transfer over a [`HostController`]: submit the URB on `endpoint` and poll
/// (running `pump` between polls) until the completion is reported, the data copied back into
/// `buffer`. Err as [`bulk_out`].
pub(crate) fn bulk_in<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    endpoint: u8,
    buffer: &mut [u8],
    pump: &mut dyn FnMut(&mut HC),
) -> Result<Completion, PipeError> {
    let urb = Urb {
        address,
        endpoint,
        transfer: Transfer::In(&mut *buffer),
    };
    controller
        .submit(&urb)
        .map_err(|_| PipeError::Unavailable)?;
    poll(controller, buffer, pump)
}

/// The shared poll loop: poll the outstanding transfer (running `pump` between polls) until
/// it completes; `in_dest` is the IN copy-back destination handed to every poll.
fn poll<HC: HostController + ?Sized>(
    controller: &mut HC,
    in_dest: &mut [u8],
    pump: &mut dyn FnMut(&mut HC),
) -> Result<Completion, PipeError> {
    for _ in 0..MAX_POLLS {
        if let Some(completion) = controller.poll_completion(in_dest) {
            return match completion.status {
                CompletionStatus::Completed => Ok(completion),
                CompletionStatus::Stalled => Err(PipeError::Stalled),
                CompletionStatus::Error => Err(PipeError::Error),
            };
        }
        pump(controller);
    }
    Err(PipeError::Error)
}

/// A bulk pipe straight over one host controller (the discovery-time pipe: the controller is at
/// hand, not yet — or already — in the registry).
pub struct DirectPipe<'a, HC: HostController + ?Sized> {
    /// The controller the transfers run on.
    pub controller: &'a mut HC,
    /// The device's address.
    pub address: u8,
}

impl<HC: HostController + ?Sized> BulkPipe for DirectPipe<'_, HC> {
    fn max_transfer(&self) -> usize {
        super::uhci::DATA_BYTES
    }

    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError> {
        bulk_out(self.controller, self.address, ep, data, &mut |_| {})
            .map(|completion| completion.transferred)
    }

    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError> {
        bulk_in(self.controller, self.address, ep, buffer, &mut |_| {})
            .map(|completion| completion.transferred)
    }
}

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
    use crate::status::{STATUS_INVALID_PARAMETER, STATUS_IO_TIMEOUT};

    /// The CBW is 31 bytes on the wire: "USBC", the tag, the data length, the flags, the LUN,
    /// the CDB length, then the zero-padded 16-byte CDB — every multi-byte field little-endian.
    #[test]
    fn the_cbw_is_byte_exact() {
        let (cdb, cdb_len) = cdb_read_10(0x0102_0304, 2);
        let cbw = Cbw {
            tag: 0xDEAD_BEEF,
            data_len: 1024,
            data_in: true,
            lun: 0,
            cdb,
            cdb_len,
        };
        assert_eq!(
            cbw.to_bytes(),
            [
                0x55, 0x53, 0x42, 0x43, // "USBC"
                0xEF, 0xBE, 0xAD, 0xDE, // tag
                0x00, 0x04, 0x00, 0x00, // data length 1024
                0x80, // data-in flag
                0x00, // LUN
                0x0A, // CDB length
                0x28, 0x00, 0x01, 0x02, 0x03, 0x04, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, // CDB zero-padded to 16
            ]
        );
        assert_eq!(cbw.to_bytes().len(), CBW_LEN);

        // An OUT command (WRITE) clears the flag.
        let (cdb, cdb_len) = cdb_write_10(7, 1);
        let cbw = Cbw {
            tag: 1,
            data_len: 512,
            data_in: false,
            lun: 0,
            cdb,
            cdb_len,
        };
        let bytes = cbw.to_bytes();
        assert_eq!(&bytes[0..4], &[0x55, 0x53, 0x42, 0x43]);
        assert_eq!(&bytes[8..12], &512u32.to_le_bytes());
        assert_eq!(bytes[12], 0);
        assert_eq!(bytes[14], 10);
        assert_eq!(bytes[15], OP_WRITE_10);
    }

    /// The CSW parses its 13 bytes ("USBS", tag, residue, status) and refuses a short buffer or
    /// a wrong signature.
    #[test]
    fn the_csw_parses_and_validates() {
        let mut bytes = [0u8; CSW_LEN];
        bytes[0..4].copy_from_slice(&CSW_SIGNATURE.to_le_bytes());
        bytes[4..8].copy_from_slice(&42u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&3u32.to_le_bytes());
        bytes[12] = CSW_STATUS_GOOD;
        assert_eq!(
            Csw::from_bytes(&bytes),
            Some(Csw {
                tag: 42,
                residue: 3,
                status: CSW_STATUS_GOOD
            })
        );
        assert_eq!(Csw::from_bytes(&bytes[..12]), None);
        bytes[0] = 0;
        assert_eq!(Csw::from_bytes(&bytes), None, "wrong signature");
    }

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

    /// The pipe error maps to its NT status.
    #[test]
    fn the_pipe_errors_map_to_statuses() {
        assert_eq!(PipeError::Stalled.status(), STATUS_IO_DEVICE_ERROR);
        assert_eq!(PipeError::Error.status(), STATUS_IO_DEVICE_ERROR);
        assert_eq!(PipeError::Unavailable.status(), STATUS_NO_SUCH_DEVICE);
        assert_ne!(STATUS_IO_TIMEOUT, STATUS_IO_DEVICE_ERROR);
        assert_ne!(STATUS_INVALID_PARAMETER, STATUS_IO_DEVICE_ERROR);
    }
}
