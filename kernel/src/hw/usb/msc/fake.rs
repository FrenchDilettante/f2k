//! The host tests' mass-storage device: a [`BulkPipe`] with a bulk-only transport device behind
//! it, faithful to the spec where the transport's recovery depends on it.
//!
//! - The device runs the BOT phases: it waits for a CBW, serves or takes the data stage, then holds
//!   its CSW until the host reads it (a CSW the host never reads stays queued).
//! - A short data stage is legal: INQUIRY and REQUEST SENSE can be scripted to answer with fewer
//!   bytes than asked, the CSW's residue saying how many fewer.
//! - The endpoints halt: a command that fails with a data stage stalls it (§6.7.2/§6.7.3), a CBW
//!   that is not valid or arrives out of phase stalls both (§6.6.1), and a halted endpoint stalls
//!   every transfer until CLEAR_FEATURE(ENDPOINT_HALT) clears it.
//! - The data toggles: host and device keep each bulk endpoint's toggle (per packet of the
//!   interface's max packet size). A timed-out IN transfer leaves the device one packet ahead, and
//!   while the toggles differ the packets are lost (the receiver takes each for a resend): only
//!   CLEAR_FEATURE (device side) with [`BulkPipe::reset_toggle`] (host side) brings them back.
//! - The class reset (Bulk-Only Mass Storage Reset) drops the transport state (back to waiting for
//!   a CBW) and keeps the halts and toggles, as §5.3.4 requires.
//! - SCSI: a UNIT ATTENTION (power on) on the first command after power-on other than INQUIRY and
//!   REQUEST SENSE; scripted NOT READY (becoming ready, or no medium) and one-shot failures; the
//!   sense REQUEST SENSE reports.
//!
//! Every packet, control request, toggle reset and delay the host sends is recorded.

use std::vec::Vec;

use super::bot::{
    Cbw,
    Csw,
    CBW_LEN,
    CSW_LEN,
    CSW_STATUS_FAILED,
    CSW_STATUS_GOOD,
    CSW_STATUS_PHASE_ERROR,
};
use super::lun::SECTOR_SIZE;
use super::pipe::{BulkPipe, ControlRequest, PipeError};
use super::sense::{
    Sense,
    ASCQ_BECOMING_READY,
    ASC_MEDIUM_NOT_PRESENT,
    ASC_NOT_READY,
    ASC_POWER_ON_RESET,
    KEY_ILLEGAL_REQUEST,
    KEY_NOT_READY,
    KEY_NO_SENSE,
    KEY_UNIT_ATTENTION,
};
use super::{
    MscInterface,
    INQUIRY_DIRECT_ACCESS,
    OP_INQUIRY,
    OP_READ_10,
    OP_READ_CAPACITY_10,
    OP_REQUEST_SENSE,
    OP_TEST_UNIT_READY,
    OP_WRITE_10,
};
use crate::hw::usb::wait::{BULK_TIMEOUT_US, CONTROL_TIMEOUT_US};

/// The test interface: number 0, bulk-OUT 0x01, bulk-IN 0x81, 64-byte packets.
pub const INTERFACE: MscInterface = MscInterface {
    number: 0,
    ep_out: 0x01,
    ep_in: 0x81,
    max_packet: 64,
};

/// The CSW a scripted corruption damages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corruption {
    /// The signature is not "USBS".
    Signature,
    /// The tag is not the CBW's.
    Tag,
    /// The residue is larger than the data stage (valid, not meaningful).
    Residue,
    /// The status is none of 0, 1, 2 (valid, not meaningful).
    Status,
}

/// The device's transport phase.
enum Phase {
    /// Waiting for a CBW.
    Idle,
    /// Serving the data stage (what is left of it), then the CSW.
    DataIn(Vec<u8>, Csw),
    /// Taking a WRITE(10)'s data stage for the sector at `lba`, then the CSW.
    DataOut { lba: u64, csw: Csw },
    /// Holding the CSW until the host reads it.
    Status(Csw),
}

/// The scripted device (see the module comment).
pub struct FakeDevice {
    /// The disk image: sector n filled with byte n at the start.
    pub image: Vec<u8>,
    /// Sectors in the image.
    pub sectors: u64,
    /// The pipe's max transfer.
    pub max: usize,
    /// Every bulk-OUT transfer the host sent, stalled or not.
    pub sent: Vec<Vec<u8>>,
    /// Every control request the host sent.
    pub controls: Vec<ControlRequest>,
    /// Every host toggle reset, by endpoint.
    pub toggle_resets: Vec<u8>,
    /// The host's delays, in µs.
    pub delays: Vec<u32>,
    /// The simulated time: the delays plus the timed-out transfers' bounds.
    pub now_us: u64,
    /// Whether bulk-IN / bulk-OUT is halted.
    pub halted_in: bool,
    /// See [`FakeDevice::halted_in`].
    pub halted_out: bool,
    /// A UNIT ATTENTION is pending (power on): set by [`FakeDevice::new`].
    pub unit_attention: bool,
    /// The next media command fails with this sense (CHECK CONDITION).
    pub fail_next: Option<Sense>,
    /// This many media commands answer NOT READY, becoming ready.
    pub becoming_ready: u32,
    /// No medium: media commands answer NOT READY, medium not present.
    pub no_medium: bool,
    /// The next command's CSW reports a phase error.
    pub phase_error_next: bool,
    /// The next CSW is damaged.
    pub corrupt_next_csw: Option<Corruption>,
    /// The next this many CSW reads stall (the CSW stays queued).
    pub stall_csw: u32,
    /// The next this many bulk-IN transfers time out (the device sends a packet the host never
    /// confirms).
    pub time_out_in: u32,
    /// The class reset stalls (a device beyond recovery).
    pub refuse_reset: bool,
    /// INQUIRY answers this many bytes (a short stage when under the 36 asked).
    pub inquiry_len: usize,
    /// REQUEST SENSE answers this many bytes.
    pub sense_len: usize,
    /// A READ(10) answers this many bytes fewer than asked (with a good CSW).
    pub read_short_by: usize,
    phase: Phase,
    /// The sense REQUEST SENSE reports next.
    sense: Sense,
    /// The toggles, [OUT, IN]: the device's and the host's.
    device_toggle: [u32; 2],
    host_toggle: [u32; 2],
}

impl FakeDevice {
    /// A device over a `sectors`-sector image whose sector n is filled with byte n, behind a
    /// pipe of `max` bytes per transfer, just powered on (a UNIT ATTENTION pending).
    pub fn new(sectors: u64, max: usize) -> Self {
        let mut image = vec![0u8; sectors as usize * SECTOR_SIZE];
        for (n, sector) in image.chunks_mut(SECTOR_SIZE).enumerate() {
            sector.fill(n as u8);
        }
        FakeDevice {
            image,
            sectors,
            max,
            sent: Vec::new(),
            controls: Vec::new(),
            toggle_resets: Vec::new(),
            delays: Vec::new(),
            now_us: 0,
            halted_in: false,
            halted_out: false,
            unit_attention: true,
            fail_next: None,
            becoming_ready: 0,
            no_medium: false,
            phase_error_next: false,
            corrupt_next_csw: None,
            stall_csw: 0,
            time_out_in: 0,
            refuse_reset: false,
            inquiry_len: 36,
            sense_len: 18,
            read_short_by: 0,
            phase: Phase::Idle,
            sense: Sense::new(KEY_NO_SENSE, 0, 0),
            device_toggle: [0; 2],
            host_toggle: [0; 2],
        }
    }

    /// The CBWs the host sent, in order.
    pub fn cbws(&self) -> Vec<Cbw> {
        self.sent
            .iter()
            .filter_map(|p| Cbw::from_bytes(p))
            .collect()
    }

    /// The opcodes of the CBWs the host sent, in order.
    pub fn ops(&self) -> Vec<u8> {
        self.cbws().iter().map(|cbw| cbw.cdb[0]).collect()
    }

    /// Whether the device holds a CSW the host has not read.
    pub fn csw_queued(&self) -> bool {
        matches!(self.phase, Phase::Status(_) | Phase::DataIn(..))
    }

    /// Whether the host's and the device's toggles agree on both bulk endpoints.
    pub fn toggles_in_step(&self) -> bool {
        self.device_toggle
            .iter()
            .zip(&self.host_toggle)
            .all(|(d, h)| d % 2 == h % 2)
    }

    /// The packets a transfer of `len` bytes takes.
    fn packets(len: usize) -> u32 {
        len.div_ceil(usize::from(INTERFACE.max_packet)).max(1) as u32
    }

    /// The check that decides a media command's fate before it runs: the pending UNIT
    /// ATTENTION, the scripted failure, no medium, becoming ready. None when it runs.
    fn check_condition(&mut self, op: u8) -> Option<Sense> {
        if op == OP_INQUIRY || op == OP_REQUEST_SENSE {
            // SPC: neither reports nor clears a UNIT ATTENTION.
            return None;
        }
        if self.unit_attention {
            self.unit_attention = false;
            return Some(Sense::new(KEY_UNIT_ATTENTION, ASC_POWER_ON_RESET, 0));
        }
        if let Some(sense) = self.fail_next.take() {
            return Some(sense);
        }
        if self.no_medium {
            return Some(Sense::new(KEY_NOT_READY, ASC_MEDIUM_NOT_PRESENT, 0));
        }
        if self.becoming_ready > 0 {
            self.becoming_ready -= 1;
            return Some(Sense::new(
                KEY_NOT_READY,
                ASC_NOT_READY,
                ASCQ_BECOMING_READY,
            ));
        }
        None
    }

    /// Take one CBW (the device idle and the CBW valid): run the command and enter its data or
    /// status phase.
    fn run_cbw(&mut self, cbw: Cbw) {
        let op = cbw.cdb[0];
        let mut csw = Csw {
            tag: cbw.tag,
            residue: 0,
            status: CSW_STATUS_GOOD,
        };
        let failure = self.check_condition(op);
        if let Some(sense) = failure {
            // CHECK CONDITION: nothing moves; a data stage is stalled (§6.7.2, §6.7.3).
            self.sense = sense;
            csw.status = CSW_STATUS_FAILED;
            csw.residue = cbw.data_len;
            if cbw.data_len > 0 {
                if cbw.data_in {
                    self.halted_in = true;
                } else {
                    self.halted_out = true;
                }
            }
            self.phase = Phase::Status(self.finish(csw));
            return;
        }
        let response = match op {
            OP_TEST_UNIT_READY => Vec::new(),
            OP_REQUEST_SENSE => {
                let mut sense = self.sense.to_fixed().to_vec();
                sense.truncate(self.sense_len);
                self.sense = Sense::new(KEY_NO_SENSE, 0, 0);
                sense
            }
            OP_INQUIRY => {
                let mut inquiry = vec![0u8; 36];
                inquiry[0] = INQUIRY_DIRECT_ACCESS;
                inquiry[4] = 36 - 5;
                inquiry.truncate(self.inquiry_len);
                inquiry
            }
            OP_READ_CAPACITY_10 => {
                let mut cap = vec![0u8; 8];
                cap[..4].copy_from_slice(&((self.sectors - 1) as u32).to_be_bytes());
                cap[4..].copy_from_slice(&(SECTOR_SIZE as u32).to_be_bytes());
                cap
            }
            OP_READ_10 => {
                let lba = u64::from(u32::from_be_bytes(cbw.cdb[2..6].try_into().unwrap()));
                let count = usize::from(u16::from_be_bytes(cbw.cdb[7..9].try_into().unwrap()));
                // The image is small: any LBA is served modulo it.
                let start = (lba % self.sectors) as usize * SECTOR_SIZE;
                let mut data = self.image[start..start + count * SECTOR_SIZE].to_vec();
                data.truncate(data.len() - self.read_short_by);
                data
            }
            OP_WRITE_10 => {
                let lba = u64::from(u32::from_be_bytes(cbw.cdb[2..6].try_into().unwrap()));
                self.phase = Phase::DataOut { lba, csw };
                return;
            }
            _ => {
                self.sense = Sense::new(KEY_ILLEGAL_REQUEST, 0x20, 0);
                csw.status = CSW_STATUS_FAILED;
                Vec::new()
            }
        };
        let mut data = response;
        data.truncate(cbw.data_len as usize);
        csw.residue = cbw.data_len - data.len() as u32;
        let csw = self.finish(csw);
        self.phase = if cbw.data_in && !data.is_empty() {
            Phase::DataIn(data, csw)
        } else {
            Phase::Status(csw)
        };
    }

    /// The scripted damage to a CSW about to be queued: a phase error, a corruption.
    fn finish(&mut self, mut csw: Csw) -> Csw {
        if core::mem::take(&mut self.phase_error_next) {
            csw.status = CSW_STATUS_PHASE_ERROR;
        }
        match self.corrupt_next_csw {
            Some(Corruption::Tag) => csw.tag = csw.tag.wrapping_add(0x100),
            Some(Corruption::Residue) => csw.residue = u32::MAX,
            Some(Corruption::Status) => csw.status = 3,
            _ => {}
        }
        csw
    }

    /// The CSW's bytes as the device sends them, the scripted signature damage applied.
    fn csw_bytes(&mut self, csw: Csw) -> [u8; CSW_LEN] {
        let mut bytes = csw.to_bytes();
        if self.corrupt_next_csw.take() == Some(Corruption::Signature) {
            bytes[0] = 0;
        }
        bytes
    }

    /// Advance both toggles of endpoint direction `dir` (0 OUT, 1 IN) by `packets`; false (and
    /// only the sender's advanced) when they were out of step, the packets lost.
    fn advance(&mut self, dir: usize, packets: u32) -> bool {
        let in_step = self.device_toggle[dir] % 2 == self.host_toggle[dir] % 2;
        if dir == 0 || in_step {
            self.host_toggle[dir] += packets;
        }
        if dir == 1 || in_step {
            self.device_toggle[dir] += packets;
        }
        in_step
    }
}

impl BulkPipe for FakeDevice {
    fn max_transfer(&self) -> usize {
        self.max
    }

    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError> {
        assert_eq!(
            ep, INTERFACE.ep_out,
            "the CBW/data go down the OUT endpoint"
        );
        self.sent.push(data.to_vec());
        if self.halted_out {
            return Err(PipeError::Stalled);
        }
        if !self.advance(0, Self::packets(data.len())) {
            // The device took the packets for resends and dropped them; the host saw them ACKed.
            return Ok(data.len() as u32);
        }
        match core::mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Idle if data.len() == CBW_LEN => match Cbw::from_bytes(data) {
                Some(cbw) => self.run_cbw(cbw),
                None => (self.halted_in, self.halted_out) = (true, true),
            },
            Phase::DataOut { lba, csw } => {
                let start = (lba % self.sectors) as usize * SECTOR_SIZE;
                self.image[start..start + data.len()].copy_from_slice(data);
                let csw = self.finish(csw);
                self.phase = Phase::Status(csw);
            }
            // Not a CBW, or a CBW while the device is mid-command: not valid or not meaningful
            // (§6.6.1), both endpoints stall until reset recovery. The phase stays as it was.
            phase => {
                self.phase = phase;
                (self.halted_in, self.halted_out) = (true, true);
            }
        }
        Ok(data.len() as u32)
    }

    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError> {
        assert_eq!(ep, INTERFACE.ep_in, "the data/CSW come up the IN endpoint");
        if self.halted_in {
            return Err(PipeError::Stalled);
        }
        let phase = core::mem::replace(&mut self.phase, Phase::Idle);
        let (bytes, next) = match phase {
            Phase::DataIn(mut data, csw) => {
                let n = data.len().min(buffer.len());
                let rest = data.split_off(n);
                let next = if rest.is_empty() {
                    Phase::Status(csw)
                } else {
                    Phase::DataIn(rest, csw)
                };
                (data, next)
            }
            Phase::Status(csw) if self.stall_csw > 0 => {
                // The CSW stays queued behind the stall.
                self.stall_csw -= 1;
                self.halted_in = true;
                self.phase = Phase::Status(csw);
                return Err(PipeError::Stalled);
            }
            Phase::Status(csw) => (self.csw_bytes(csw).to_vec(), Phase::Idle),
            // Nothing to send: the device NAKs until the host gives up.
            phase @ (Phase::Idle | Phase::DataOut { .. }) => {
                self.phase = phase;
                self.now_us += u64::from(BULK_TIMEOUT_US);
                return Err(PipeError::TimedOut);
            }
        };
        self.phase = next;
        let packets = Self::packets(bytes.len());
        if self.time_out_in > 0 {
            // The device sent its first packet and counts it delivered; the host never
            // confirmed it, and cancelled the transfer at the bound.
            self.time_out_in -= 1;
            self.device_toggle[1] += 1;
            self.now_us += u64::from(BULK_TIMEOUT_US);
            return Err(PipeError::TimedOut);
        }
        if !self.advance(1, packets) {
            // The host took every packet for a resend and dropped it, waiting for one that
            // never comes.
            self.now_us += u64::from(BULK_TIMEOUT_US);
            return Err(PipeError::TimedOut);
        }
        buffer[..bytes.len()].copy_from_slice(&bytes);
        Ok(bytes.len() as u32)
    }

    fn control(&mut self, request: ControlRequest) -> Result<(), PipeError> {
        self.controls.push(request);
        if request == ControlRequest::bulk_only_reset(INTERFACE.number) {
            if self.refuse_reset {
                self.now_us += u64::from(CONTROL_TIMEOUT_US);
                return Err(PipeError::TimedOut);
            }
            // The transport state goes; the halts and toggles stay (§5.3.4).
            self.phase = Phase::Idle;
            return Ok(());
        }
        for (dir, ep) in [(0, INTERFACE.ep_out), (1, INTERFACE.ep_in)] {
            if request == ControlRequest::clear_halt(ep) {
                if dir == 0 {
                    self.halted_out = false;
                } else {
                    self.halted_in = false;
                }
                self.device_toggle[dir] = 0;
                return Ok(());
            }
        }
        Err(PipeError::Stalled)
    }

    fn reset_toggle(&mut self, ep: u8) {
        self.toggle_resets.push(ep);
        self.host_toggle[usize::from(ep & 0x80 != 0)] = 0;
    }

    fn delay_us(&mut self, microseconds: u32) {
        self.delays.push(microseconds);
        self.now_us += u64::from(microseconds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hw::usb::msc::cdb_test_unit_ready;

    fn cbw(tag: u32) -> [u8; CBW_LEN] {
        let (cdb, cdb_len) = cdb_test_unit_ready();
        Cbw {
            tag,
            data_len: 0,
            data_in: false,
            lun: 0,
            cdb,
            cdb_len,
        }
        .to_bytes()
    }

    /// The device holds its CSW until it is read, a CBW out of phase halts both endpoints, a
    /// halt persists until CLEAR_FEATURE, and the class reset drops the queued CSW but keeps the
    /// halts.
    #[test]
    fn the_fake_keeps_phase_and_halt_state() {
        let mut dev = FakeDevice::new(4, 1024);
        dev.unit_attention = false;
        assert_eq!(dev.bulk_out(0x01, &cbw(1)), Ok(31));
        assert!(dev.csw_queued());
        // A second CBW while the CSW is queued: both endpoints halt, and stay halted.
        assert_eq!(dev.bulk_out(0x01, &cbw(2)), Ok(31));
        let mut csw = [0u8; CSW_LEN];
        for _ in 0..2 {
            assert_eq!(dev.bulk_in(0x81, &mut csw), Err(PipeError::Stalled));
            assert_eq!(dev.bulk_out(0x01, &cbw(3)), Err(PipeError::Stalled));
        }
        // The class reset keeps the halts and drops the CSW.
        assert_eq!(dev.control(ControlRequest::bulk_only_reset(0)), Ok(()));
        assert!(dev.halted_in && dev.halted_out && !dev.csw_queued());
        assert_eq!(dev.control(ControlRequest::clear_halt(0x81)), Ok(()));
        assert_eq!(dev.control(ControlRequest::clear_halt(0x01)), Ok(()));
        assert_eq!(dev.bulk_out(0x01, &cbw(4)), Ok(31));
        assert_eq!(dev.bulk_in(0x81, &mut csw), Ok(13));
        assert_eq!(Csw::from_bytes(&csw).unwrap().tag, 4);
        // Nothing queued: the IN transfer times out.
        assert_eq!(dev.bulk_in(0x81, &mut csw), Err(PipeError::TimedOut));
    }

    /// A timed-out IN transfer leaves the toggles out of step: the next IN transfer is lost
    /// until both sides are reset to DATA0.
    #[test]
    fn a_timeout_leaves_the_toggles_out_of_step() {
        let mut dev = FakeDevice::new(4, 1024);
        dev.unit_attention = false;
        dev.time_out_in = 1;
        let mut csw = [0u8; CSW_LEN];
        assert_eq!(dev.bulk_out(0x01, &cbw(1)), Ok(31));
        assert_eq!(dev.bulk_in(0x81, &mut csw), Err(PipeError::TimedOut));
        assert!(!dev.toggles_in_step());
        assert_eq!(dev.bulk_out(0x01, &cbw(2)), Ok(31));
        assert_eq!(
            dev.bulk_in(0x81, &mut csw),
            Err(PipeError::TimedOut),
            "lost"
        );
        assert_eq!(dev.control(ControlRequest::clear_halt(0x81)), Ok(()));
        dev.reset_toggle(0x81);
        assert!(dev.toggles_in_step());
    }
}
