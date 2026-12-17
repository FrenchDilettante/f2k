//! The bulk-only transport (USB Mass Storage Class Bulk-Only Transport 1.0): the 31-byte CBW and
//! 13-byte CSW, byte-exact, and the transport's state machine ([`Bot`]) that runs one command
//! over a [`BulkPipe`] and keeps host and device in step when the command goes wrong.
//!
//! One command ([`Bot::command`]):
//!
//! - The CBW goes down the bulk-OUT endpoint, carrying a tag no other CBW of the LUN carries.
//! - The data stage, when the command has one. A short IN stage is legal (§6.7.2: the device had
//!   less data than asked; the CSW's residue says how much less) and the CSW is read after it. A
//!   stalled data stage has its endpoint's halt cleared (CLEAR_FEATURE(ENDPOINT_HALT), the host
//!   toggle reset with it) and the CSW is read (§6.7.2, §6.7.3).
//! - The CSW, from the bulk-IN endpoint. A stalled CSW read has the bulk-IN halt cleared and is
//!   read once more (§6.7.2, figure 2). The CSW is checked valid (13 bytes, the signature, the
//!   CBW's tag) and meaningful (status 0, 1 or 2; a residue no larger than the data stage) (§6.3).
//! - Status 1 (command failed): REQUEST SENSE, under a fresh tag, and the sense goes back with the
//!   failure.
//! - Status 2 (phase error), an invalid or meaningless CSW, a timed-out transfer, a second stall,
//!   or any other transfer failure: the host has lost sync with the device. Reset recovery
//!   (§5.3.4): the class-specific Bulk-Only Mass Storage Reset, then CLEAR_FEATURE(ENDPOINT_HALT)
//!   to bulk-IN, then to bulk-OUT, each clear returning the host toggle to DATA0 as the device's
//!   own returns. The command did not complete; after a successful recovery the next one runs on a
//!   device in step again.

use super::pipe::{BulkPipe, ControlRequest, PipeError};
use super::sense::{Sense, SENSE_LEN};
use super::{cdb_request_sense, Cdb, MscInterface, CBWCB_LEN};
use crate::status::{NtStatus, STATUS_IO_DEVICE_ERROR, STATUS_IO_TIMEOUT, STATUS_NO_SUCH_DEVICE};

// --- The framing ---------------------------------------------------------------------------------

/// The command block wrapper's length: 31 bytes.
pub const CBW_LEN: usize = 31;
/// The command status wrapper's length: 13 bytes.
pub const CSW_LEN: usize = 13;
/// The CBW's signature, as the packet's first four bytes are ("USBC", little-endian on the wire).
pub const CBW_SIGNATURE: u32 = 0x4342_5355;
/// The CSW's signature ("USBS").
pub const CSW_SIGNATURE: u32 = 0x5342_5355;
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

    /// Parse a CBW out of its 31 bytes. None when the length or the signature is not a CBW's.
    pub fn from_bytes(bytes: &[u8]) -> Option<Cbw> {
        if bytes.len() != CBW_LEN || bytes[0..4] != CBW_SIGNATURE.to_le_bytes() {
            return None;
        }
        Some(Cbw {
            tag: u32::from_le_bytes(bytes[4..8].try_into().ok()?),
            data_len: u32::from_le_bytes(bytes[8..12].try_into().ok()?),
            data_in: bytes[12] & CBW_FLAG_DATA_IN != 0,
            lun: bytes[13],
            cdb: bytes[15..31].try_into().ok()?,
            cdb_len: bytes[14],
        })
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

    /// The CSW as its 13 bytes on the wire.
    pub fn to_bytes(self) -> [u8; CSW_LEN] {
        let mut bytes = [0u8; CSW_LEN];
        bytes[0..4].copy_from_slice(&CSW_SIGNATURE.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.tag.to_le_bytes());
        bytes[8..12].copy_from_slice(&self.residue.to_le_bytes());
        bytes[12] = self.status;
        bytes
    }
}

/// A command's data stage: received from the device, or sent to it.
pub enum Stage<'a> {
    /// Device to host: fill the buffer.
    In(&'a mut [u8]),
    /// Host to device: send the buffer's contents.
    Out(&'a [u8]),
}

impl Stage<'_> {
    /// The same stage over a shorter borrow, so a command can be sent again.
    pub fn reborrow(&mut self) -> Stage<'_> {
        match self {
            Stage::In(data) => Stage::In(data),
            Stage::Out(data) => Stage::Out(data),
        }
    }
}

// --- What a command comes to --------------------------------------------------------------------

/// A command the device completed with a valid CSW of status 0 or 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The bytes the data stage actually moved (a short IN stage moves fewer than asked).
    pub transferred: u32,
    /// The CSW's dCSWDataResidue: how much of the data stage the device did not process.
    pub residue: u32,
    /// Passed, or failed with the sense REQUEST SENSE fetched.
    pub status: CommandStatus,
}

/// How a completed command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandStatus {
    /// CSW status 0.
    Passed,
    /// CSW status 1, with the sense data (None when REQUEST SENSE could not fetch it).
    Failed(Option<Sense>),
}

/// Why the host lost sync with the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desync {
    /// An endpoint stalled where the spec allows none (the CBW, a second CSW stall).
    Stalled,
    /// The CSW reported a phase error (status 2).
    PhaseError,
    /// The CSW was not valid (length, signature, tag) or not meaningful (status, residue).
    InvalidCsw,
    /// A transfer did not complete in time and was cancelled.
    TimedOut,
    /// A transfer failed on the bus or the controller refused it.
    Error,
}

/// A command the transport could not complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportError {
    /// Sync was lost and reset recovery brought the device back: the command did not complete,
    /// and the next one runs on a device in step.
    Recovered(Desync),
    /// Sync was lost and reset recovery failed: the device is not usable.
    ResetFailed(Desync),
    /// The pipe has no running controller under it.
    Unavailable,
}

impl TransportError {
    /// The NT status the failed command completes with: a timeout is STATUS_IO_TIMEOUT, a
    /// controller that is gone STATUS_NO_SUCH_DEVICE, anything else the device error.
    pub const fn status(self) -> NtStatus {
        match self {
            TransportError::Recovered(Desync::TimedOut)
            | TransportError::ResetFailed(Desync::TimedOut) => STATUS_IO_TIMEOUT,
            TransportError::Unavailable => STATUS_NO_SUCH_DEVICE,
            _ => STATUS_IO_DEVICE_ERROR,
        }
    }
}

/// Why one exchange stopped short.
enum Lost {
    /// Out of step with the device: reset recovery is due.
    Desync(Desync),
    /// No controller.
    Unavailable,
}

impl From<PipeError> for Lost {
    fn from(error: PipeError) -> Self {
        match error {
            PipeError::Stalled => Lost::Desync(Desync::Stalled),
            PipeError::Error => Lost::Desync(Desync::Error),
            PipeError::TimedOut => Lost::Desync(Desync::TimedOut),
            PipeError::Unavailable => Lost::Unavailable,
        }
    }
}

// --- The transport -------------------------------------------------------------------------------

/// The bulk-only transport to one MSC interface over a pipe: the pipe, the interface's endpoints
/// and number, and the CBW tag counter.
pub struct Bot<P> {
    /// The pipe the transfers and control requests run over.
    pub pipe: P,
    interface: MscInterface,
    tag: u32,
}

impl<P: BulkPipe> Bot<P> {
    /// The transport over `pipe` to `interface`, the tag counter at 0.
    pub const fn new(pipe: P, interface: MscInterface) -> Self {
        Bot {
            pipe,
            interface,
            tag: 0,
        }
    }

    /// The next CBW tag: every CBW, REQUEST SENSE included, takes its own.
    fn next_tag(&mut self) -> u32 {
        self.tag = self.tag.wrapping_add(1);
        self.tag
    }

    /// Run one command: CBW, the data stage, CSW, with the transport's stall handling; on CSW
    /// status 1 the REQUEST SENSE; on a lost sync the reset recovery (see the module comment).
    pub fn command(
        &mut self,
        cdb: &Cdb,
        stage: Option<Stage<'_>>,
    ) -> Result<Reply, TransportError> {
        let mut reply = self
            .exchange(cdb, stage)
            .map_err(|lost| self.recover(lost))?;
        if let CommandStatus::Failed(_) = reply.status {
            let mut sense = [0u8; SENSE_LEN];
            let fetched = self
                .exchange(
                    &cdb_request_sense(SENSE_LEN as u8),
                    Some(Stage::In(&mut sense)),
                )
                .map_err(|lost| self.recover(lost))?;
            let decoded = match fetched.status {
                CommandStatus::Passed => Sense::parse(&sense[..fetched.transferred as usize]),
                CommandStatus::Failed(_) => None,
            };
            reply.status = CommandStatus::Failed(decoded);
        }
        Ok(reply)
    }

    /// Reset recovery (§5.3.4): the Bulk-Only Mass Storage Reset to the interface, then
    /// CLEAR_FEATURE(ENDPOINT_HALT) to bulk-IN and to bulk-OUT, the host toggle of each returned
    /// to DATA0 as its clear completes. Err when a request failed.
    pub fn reset_recovery(&mut self) -> Result<(), PipeError> {
        self.pipe
            .control(ControlRequest::bulk_only_reset(self.interface.number))?;
        self.clear_halt(self.interface.ep_in)?;
        self.clear_halt(self.interface.ep_out)
    }

    /// CLEAR_FEATURE(ENDPOINT_HALT) to `ep`, then the host toggle reset to match the device's.
    fn clear_halt(&mut self, ep: u8) -> Result<(), PipeError> {
        self.pipe.control(ControlRequest::clear_halt(ep))?;
        self.pipe.reset_toggle(ep);
        Ok(())
    }

    /// Bring a lost exchange back into step: reset recovery for a desync, reported as recovered
    /// or failed.
    fn recover(&mut self, lost: Lost) -> TransportError {
        let Lost::Desync(why) = lost else {
            return TransportError::Unavailable;
        };
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: msc interface {}: lost sync ({why:?}), reset recovery",
            self.interface.number
        );
        match self.reset_recovery() {
            Ok(()) => TransportError::Recovered(why),
            Err(PipeError::Unavailable) => TransportError::Unavailable,
            Err(_) => TransportError::ResetFailed(why),
        }
    }

    /// One CBW → data → CSW exchange under a fresh tag, with the stall handling the spec gives
    /// the data stage and the CSW, and no recovery of its own.
    fn exchange(&mut self, cdb: &Cdb, mut stage: Option<Stage<'_>>) -> Result<Reply, Lost> {
        // A zero-length stage is no data stage.
        if matches!(&stage, Some(Stage::In(data)) if data.is_empty())
            || matches!(&stage, Some(Stage::Out(data)) if data.is_empty())
        {
            stage = None;
        }
        let (data_in, data_len) = match &stage {
            Some(Stage::In(data)) => (true, data.len() as u32),
            Some(Stage::Out(data)) => (false, data.len() as u32),
            None => (false, 0),
        };
        let tag = self.next_tag();
        let cbw = Cbw {
            tag,
            data_len,
            data_in,
            lun: 0,
            cdb: cdb.0,
            cdb_len: cdb.1,
        };
        let (ep_out, ep_in) = (self.interface.ep_out, self.interface.ep_in);
        if self.pipe.bulk_out(ep_out, &cbw.to_bytes())? as usize != CBW_LEN {
            return Err(Lost::Desync(Desync::Error));
        }
        let moved = match stage {
            Some(Stage::In(data)) => self.data_stage(ep_in, |pipe| pipe.bulk_in(ep_in, data))?,
            Some(Stage::Out(data)) => {
                self.data_stage(ep_out, |pipe| pipe.bulk_out(ep_out, data))?
            }
            None => 0,
        };
        let csw = self.read_csw()?;
        // Valid (§6.3.1): the tag is the CBW's. Meaningful (§6.3.2): a known status, and a
        // residue no larger than the data stage asked for.
        if csw.tag != tag {
            return Err(Lost::Desync(Desync::InvalidCsw));
        }
        let status = match csw.status {
            CSW_STATUS_GOOD => CommandStatus::Passed,
            CSW_STATUS_FAILED => CommandStatus::Failed(None),
            CSW_STATUS_PHASE_ERROR => return Err(Lost::Desync(Desync::PhaseError)),
            _ => return Err(Lost::Desync(Desync::InvalidCsw)),
        };
        if csw.residue > data_len {
            return Err(Lost::Desync(Desync::InvalidCsw));
        }
        Ok(Reply {
            transferred: moved.min(data_len),
            residue: csw.residue,
            status,
        })
    }

    /// Run a data stage on `ep`: the bytes moved, or 0 when the device stalled the endpoint and
    /// its halt was cleared (the CSW follows either way).
    fn data_stage(
        &mut self,
        ep: u8,
        transfer: impl FnOnce(&mut P) -> Result<u32, PipeError>,
    ) -> Result<u32, Lost> {
        match transfer(&mut self.pipe) {
            Ok(moved) => Ok(moved),
            Err(PipeError::Stalled) => {
                self.clear_halt(ep)?;
                Ok(0)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Read the CSW: once more after a stall whose halt was cleared. Err when the second read
    /// fails too, or the CSW is not 13 bytes with the CSW signature.
    fn read_csw(&mut self) -> Result<Csw, Lost> {
        let ep_in = self.interface.ep_in;
        let mut bytes = [0u8; CSW_LEN];
        let moved = match self.pipe.bulk_in(ep_in, &mut bytes) {
            Err(PipeError::Stalled) => {
                self.clear_halt(ep_in)?;
                self.pipe.bulk_in(ep_in, &mut bytes)?
            }
            other => other?,
        };
        if moved as usize != CSW_LEN {
            return Err(Lost::Desync(Desync::InvalidCsw));
        }
        Csw::from_bytes(&bytes).ok_or(Lost::Desync(Desync::InvalidCsw))
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::super::fake::{Corruption, FakeDevice, INTERFACE};
    use super::super::sense::{KEY_MEDIUM_ERROR, KEY_UNIT_ATTENTION};
    use super::super::{
        cdb_inquiry,
        cdb_read_10,
        cdb_test_unit_ready,
        cdb_write_10,
        OP_INQUIRY,
        OP_READ_10,
        OP_REQUEST_SENSE,
        OP_TEST_UNIT_READY,
        OP_WRITE_10,
    };
    use super::*;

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
        assert_eq!(Cbw::from_bytes(&cbw.to_bytes()), Some(cbw));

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
        assert_eq!(Cbw::from_bytes(&bytes[..30]), None);
    }

    /// The CSW parses its 13 bytes ("USBS", tag, residue, status) and refuses a short buffer or
    /// a wrong signature.
    #[test]
    fn the_csw_parses_and_validates() {
        let csw = Csw {
            tag: 42,
            residue: 3,
            status: CSW_STATUS_GOOD,
        };
        let mut bytes = csw.to_bytes();
        assert_eq!(&bytes[0..4], b"USBS");
        assert_eq!(Csw::from_bytes(&bytes), Some(csw));
        assert_eq!(Csw::from_bytes(&bytes[..12]), None);
        bytes[0] = 0;
        assert_eq!(Csw::from_bytes(&bytes), None, "wrong signature");
    }

    /// A transport over a device past its power-on UNIT ATTENTION.
    fn ready() -> Bot<FakeDevice> {
        let mut dev = FakeDevice::new(64, 1024);
        dev.unit_attention = false;
        Bot::new(dev, INTERFACE)
    }

    /// Reset recovery's requests, in the spec's order: the class reset, then clear halt on
    /// bulk-IN, then on bulk-OUT.
    fn recovery() -> Vec<ControlRequest> {
        vec![
            ControlRequest::bulk_only_reset(0),
            ControlRequest::clear_halt(0x81),
            ControlRequest::clear_halt(0x01),
        ]
    }

    /// TEST UNIT READY passes on the device: the check that it is in step again.
    fn passes(bot: &mut Bot<FakeDevice>) {
        let reply = bot.command(&cdb_test_unit_ready(), None).expect("in step");
        assert_eq!(reply.status, CommandStatus::Passed);
        assert!(!bot.pipe.csw_queued(), "the CSW was read");
    }

    /// A READ whose data stage the device stalls (a medium error): the host clears the bulk-IN
    /// halt (and its toggle), reads the CSW (status 1), and fetches the sense — no reset.
    #[test]
    fn a_data_stage_stall_is_cleared_and_the_csw_read() {
        let mut bot = ready();
        bot.pipe.fail_next = Some(Sense::new(KEY_MEDIUM_ERROR, 0x11, 0));
        let mut buffer = [0u8; 1024];
        let reply = bot
            .command(&cdb_read_10(0, 2), Some(Stage::In(&mut buffer)))
            .unwrap();
        assert_eq!(
            reply,
            Reply {
                transferred: 0,
                residue: 1024,
                status: CommandStatus::Failed(Some(Sense::new(KEY_MEDIUM_ERROR, 0x11, 0))),
            }
        );
        assert_eq!(bot.pipe.controls, [ControlRequest::clear_halt(0x81)]);
        assert_eq!(bot.pipe.toggle_resets, [0x81]);
        assert_eq!(bot.pipe.ops(), [OP_READ_10, OP_REQUEST_SENSE]);
        passes(&mut bot);

        // The same for a WRITE's data stage: bulk-OUT's halt is cleared.
        bot.pipe.controls.clear();
        bot.pipe.fail_next = Some(Sense::new(KEY_MEDIUM_ERROR, 0x0C, 0));
        let reply = bot
            .command(&cdb_write_10(0, 1), Some(Stage::Out(&[0xAA; 512])))
            .unwrap();
        assert_eq!(
            reply.status,
            CommandStatus::Failed(Some(Sense::new(3, 0x0C, 0)))
        );
        assert_eq!(bot.pipe.controls, [ControlRequest::clear_halt(0x01)]);
        passes(&mut bot);
    }

    /// A stalled CSW read is cleared and read once more; a second stall is a lost sync, and
    /// reset recovery follows.
    #[test]
    fn a_stalled_csw_is_retried_once() {
        let mut bot = ready();
        bot.pipe.stall_csw = 1;
        let reply = bot.command(&cdb_test_unit_ready(), None).unwrap();
        assert_eq!(reply.status, CommandStatus::Passed);
        assert_eq!(bot.pipe.controls, [ControlRequest::clear_halt(0x81)]);
        assert_eq!(bot.pipe.toggle_resets, [0x81]);

        let mut bot = ready();
        bot.pipe.stall_csw = 2;
        assert_eq!(
            bot.command(&cdb_test_unit_ready(), None),
            Err(TransportError::Recovered(Desync::Stalled))
        );
        let mut expected = vec![ControlRequest::clear_halt(0x81)];
        expected.extend(recovery());
        assert_eq!(bot.pipe.controls, expected);
        passes(&mut bot);
    }

    /// A phase error: class reset, clear halt IN, clear halt OUT, in that order, both host
    /// toggles reset; the command fails as recovered, and the next command succeeds.
    #[test]
    fn a_phase_error_runs_reset_recovery() {
        let mut bot = ready();
        bot.pipe.phase_error_next = true;
        let mut buffer = [0u8; 512];
        assert_eq!(
            bot.command(&cdb_read_10(3, 1), Some(Stage::In(&mut buffer))),
            Err(TransportError::Recovered(Desync::PhaseError))
        );
        assert_eq!(bot.pipe.controls, recovery());
        assert_eq!(bot.pipe.toggle_resets, [0x81, 0x01]);
        assert!(bot.pipe.toggles_in_step());
        let reply = bot
            .command(&cdb_read_10(3, 1), Some(Stage::In(&mut buffer)))
            .unwrap();
        assert_eq!(reply.status, CommandStatus::Passed);
        assert!(buffer.iter().all(|&b| b == 3));
    }

    /// A CSW with a bad signature or another command's tag is not valid: reset recovery, and
    /// the next command succeeds.
    #[test]
    fn an_invalid_csw_runs_reset_recovery() {
        for corruption in [Corruption::Signature, Corruption::Tag] {
            let mut bot = ready();
            bot.pipe.corrupt_next_csw = Some(corruption);
            assert_eq!(
                bot.command(&cdb_test_unit_ready(), None),
                Err(TransportError::Recovered(Desync::InvalidCsw)),
                "{corruption:?}"
            );
            assert_eq!(bot.pipe.controls, recovery());
            assert_eq!(bot.pipe.toggle_resets, [0x81, 0x01]);
            passes(&mut bot);
        }
    }

    /// A timed-out CSW read (the device's toggle now a packet ahead): reset recovery brings both
    /// sides back to DATA0, the error says timeout, and the next command succeeds — where,
    /// without the recovery, the next command's IN transfers would be lost.
    #[test]
    fn a_timeout_runs_reset_recovery() {
        let mut bot = ready();
        bot.pipe.time_out_in = 1;
        let error = bot.command(&cdb_test_unit_ready(), None).unwrap_err();
        assert_eq!(error, TransportError::Recovered(Desync::TimedOut));
        assert_eq!(error.status(), STATUS_IO_TIMEOUT);
        assert_eq!(bot.pipe.controls, recovery());
        assert!(bot.pipe.toggles_in_step());
        passes(&mut bot);

        // A timed-out data stage: the device moved on to its CSW, which the class reset drops.
        let mut bot = ready();
        bot.pipe.time_out_in = 1;
        let mut buffer = [0u8; 36];
        assert_eq!(
            bot.command(&cdb_inquiry(36), Some(Stage::In(&mut buffer))),
            Err(TransportError::Recovered(Desync::TimedOut))
        );
        assert!(!bot.pipe.csw_queued());
        passes(&mut bot);
    }

    /// Short replies are legal: an INQUIRY answering 5 of 36 bytes passes with the transferred
    /// length and the residue, its CSW read, so the next command is not confused by it; a short
    /// REQUEST SENSE still decodes.
    #[test]
    fn short_replies_pass_and_leave_no_csw_behind() {
        let mut bot = ready();
        bot.pipe.inquiry_len = 5;
        let mut inquiry = [0u8; 36];
        let reply = bot
            .command(&cdb_inquiry(36), Some(Stage::In(&mut inquiry)))
            .unwrap();
        assert_eq!(
            reply,
            Reply {
                transferred: 5,
                residue: 31,
                status: CommandStatus::Passed,
            }
        );
        assert_eq!(inquiry[4], 31);
        passes(&mut bot);
        assert!(bot.pipe.controls.is_empty(), "no recovery was needed");

        bot.pipe.sense_len = 14;
        bot.pipe.fail_next = Some(Sense::new(KEY_UNIT_ATTENTION, 0x28, 0));
        let reply = bot.command(&cdb_test_unit_ready(), None).unwrap();
        assert_eq!(
            reply.status,
            CommandStatus::Failed(Some(Sense::new(KEY_UNIT_ATTENTION, 0x28, 0)))
        );
        passes(&mut bot);
        assert!(bot.pipe.controls.is_empty());
    }

    /// Every CBW takes its own tag: the REQUEST SENSE after a failed command does not reuse the
    /// next command's.
    #[test]
    fn every_cbw_takes_a_fresh_tag() {
        let mut bot = Bot::new(FakeDevice::new(64, 1024), INTERFACE);
        // The power-on UNIT ATTENTION fails the first TEST UNIT READY: REQUEST SENSE follows.
        let reply = bot.command(&cdb_test_unit_ready(), None).unwrap();
        assert!(matches!(reply.status, CommandStatus::Failed(Some(s)) if s.unit_attention()));
        passes(&mut bot);
        let mut inquiry = [0u8; 36];
        bot.command(&cdb_inquiry(36), Some(Stage::In(&mut inquiry)))
            .unwrap();
        let cbws = bot.pipe.cbws();
        let ops: Vec<u8> = cbws.iter().map(|cbw| cbw.cdb[0]).collect();
        assert_eq!(
            ops,
            [
                OP_TEST_UNIT_READY,
                OP_REQUEST_SENSE,
                OP_TEST_UNIT_READY,
                OP_INQUIRY
            ]
        );
        let tags: Vec<u32> = cbws.iter().map(|cbw| cbw.tag).collect();
        assert_eq!(tags, [1, 2, 3, 4]);
    }

    /// A class reset the device does not answer: the recovery failed, and the error says so.
    #[test]
    fn a_failed_reset_is_reported() {
        let mut bot = ready();
        bot.pipe.phase_error_next = true;
        bot.pipe.refuse_reset = true;
        let error = bot.command(&cdb_test_unit_ready(), None).unwrap_err();
        assert_eq!(error, TransportError::ResetFailed(Desync::PhaseError));
        assert_eq!(error.status(), STATUS_IO_DEVICE_ERROR);
        assert_eq!(bot.pipe.controls, [ControlRequest::bulk_only_reset(0)]);
    }

    /// A CSW whose residue is larger than the data stage is not meaningful; neither is an
    /// unknown status. Both are lost syncs.
    #[test]
    fn a_meaningless_csw_runs_reset_recovery() {
        for corruption in [Corruption::Residue, Corruption::Status] {
            let mut bot = ready();
            bot.pipe.corrupt_next_csw = Some(corruption);
            assert_eq!(
                bot.command(&cdb_test_unit_ready(), None),
                Err(TransportError::Recovered(Desync::InvalidCsw)),
                "{corruption:?}"
            );
            assert_eq!(bot.pipe.controls, recovery());
            passes(&mut bot);
        }
    }

    /// A CBW the device stalls (its endpoints halted by an earlier invalid CBW): reset recovery
    /// clears both halts and the next command succeeds.
    #[test]
    fn a_stalled_cbw_runs_reset_recovery() {
        let mut bot = ready();
        bot.pipe.bulk_out(0x01, &[0; 3]).unwrap(); // not a CBW: halts both endpoints
        assert!(bot.pipe.halted_in && bot.pipe.halted_out);
        assert_eq!(
            bot.command(&cdb_test_unit_ready(), None),
            Err(TransportError::Recovered(Desync::Stalled)),
            "the CBW stalls"
        );
        assert_eq!(bot.pipe.controls, recovery());
        passes(&mut bot);
    }
}
