//! The mass-storage LUN as a block device: [`MscLun`] runs its SCSI commands over the bulk-only
//! transport ([`Bot`]) and serves whole 512-byte sectors through [`crate::block::BlockDevice`],
//! so the block registry treats a USB key like any other disk.
//!
//! The LUN is a shared static once discovered, so `read`/`write` take `&self` and serialize
//! through a spin gate: the transport (pipe and CBW tag counter) and the failed flag live behind
//! it, while the capacity and flags [`MscLun::init`] probed are plain fields, set before the LUN
//! is shared.
//!
//! The SCSI-level retries, on top of the transport's own stall handling and reset recovery:
//!
//! - Every command is sent again once after a UNIT ATTENTION (a reset, power-on or medium change
//!   the device reports once; the command did not run) and once after a lost sync that reset
//!   recovery brought back. Nothing else is retried: a MEDIUM ERROR, for one, stands.
//! - The probe's TEST UNIT READY is tried up to [`TUR_TRIES`] times, [`TUR_RETRY_DELAY_US`] apart,
//!   while the device answers UNIT ATTENTION or NOT READY "becoming ready" (a disk spinning up);
//!   "medium not present" ends the probe with STATUS_NO_MEDIA_IN_DEVICE at once.
//! - A reset recovery that fails marks the LUN failed: every later read and write fails at once
//!   with STATUS_IO_DEVICE_ERROR instead of waiting out the transfers' bounds again.

use super::bot::{Bot, CommandStatus, Reply, TransportError};
use super::sense::failed_status;
use super::{
    cdb_inquiry,
    cdb_read_10,
    cdb_read_capacity_10,
    cdb_test_unit_ready,
    cdb_write_10,
    BulkPipe,
    Cdb,
    MscInterface,
    Stage,
    INQUIRY_DIRECT_ACCESS,
};
use crate::block::{check_request, BlockDevice, BusType, DeviceInfo, DeviceKind};
use crate::status::{
    NtStatus,
    STATUS_DEVICE_NOT_READY,
    STATUS_INVALID_DEVICE_REQUEST,
    STATUS_INVALID_PARAMETER,
    STATUS_IO_DEVICE_ERROR,
    STATUS_MEDIA_WRITE_PROTECTED,
    STATUS_NO_MEDIA_IN_DEVICE,
};
use crate::sync::spin::SpinLock;
use crate::sync::SyncCell;

/// The LUN's sector size: the transparent command set's block size this slice serves.
pub const SECTOR_SIZE: usize = 512;

/// The INQUIRY data's size the probe asks for.
const INQUIRY_LEN: usize = 36;
/// The INQUIRY bytes the probe needs: byte 0, the peripheral device type.
const INQUIRY_MIN: u32 = 1;
/// The READ CAPACITY(10) data's size, all of which the probe needs.
const CAPACITY_LEN: usize = 8;

/// How many TEST UNIT READY the probe sends while the device reports UNIT ATTENTION or
/// becoming ready.
pub const TUR_TRIES: u32 = 50;
/// The wait between two TEST UNIT READY tries: 100 ms, so the tries span about 5 s.
pub const TUR_RETRY_DELAY_US: u32 = 100_000;

/// What the probe's wait for the unit to be ready saw (for the discovery's report).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Readiness {
    /// TEST UNIT READY commands sent.
    pub tries: u32,
    /// UNIT ATTENTION answers among them.
    pub unit_attentions: u32,
    /// NOT READY, becoming ready, answers among them.
    pub not_ready: u32,
}

/// The state the spin gate guards: the transport, and whether the LUN failed for good.
struct State<P> {
    bot: Bot<P>,
    failed: bool,
}

/// One USB mass-storage logical unit: a removable disk of 512-byte sectors over a bulk pipe.
pub struct MscLun<P> {
    /// The gate serializing the pipe's use: one command at a time.
    gate: SpinLock,
    /// The transport and the failed flag, reached only while the gate is held.
    state: SyncCell<State<P>>,
    /// The device's address (for the reports).
    address: u8,
    /// Sectors on the LUN, probed by [`MscLun::init`].
    sectors: u64,
    /// Whether the LUN refuses writes (probed).
    read_only: bool,
    /// What the probe's TEST UNIT READY loop saw.
    readiness: Readiness,
}

// SAFETY: the LUN is shared as a static; the pipe is reached only through the gate, which hands
// it to one caller at a time, and the plain fields are written only by `init`, before the LUN
// is shared. `P: Send` carries the pipe across threads.
impl<P: BulkPipe + Send> BlockDevice for MscLun<P> {
    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            kind: DeviceKind::Disk,
            bus: BusType::Usb,
            sector_size: SECTOR_SIZE as u32,
            sectors: self.sectors,
            removable: true,
            read_only: self.read_only,
        }
    }

    /// Read the run, one READ(10) per chunk of at most the pipe's max transfer.
    fn read(&self, lba: u64, buffer: &mut [u8]) -> Result<(), NtStatus> {
        self.run(lba, Run::Read(buffer))
    }

    /// Write the run, the same chunking with WRITE(10).
    fn write(&self, lba: u64, buffer: &[u8]) -> Result<(), NtStatus> {
        if self.read_only {
            return Err(STATUS_MEDIA_WRITE_PROTECTED);
        }
        self.run(lba, Run::Write(buffer))
    }
}

/// A run's direction and buffer.
enum Run<'a> {
    /// Read into the buffer.
    Read(&'a mut [u8]),
    /// Write from the buffer.
    Write(&'a [u8]),
}

impl<P: BulkPipe> State<P> {
    /// Run one command with the SCSI-level retries (see the module comment): Ok with the reply
    /// when it passed (or completed with a RECOVERED ERROR), Err with the status otherwise. A
    /// failed LUN fails at once; a failed reset recovery fails the LUN.
    fn command(&mut self, cdb: &Cdb, mut stage: Option<Stage<'_>>) -> Result<Reply, NtStatus> {
        if self.failed {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        let (mut attention_retry, mut recovery_retry) = (true, true);
        loop {
            match self.bot.command(cdb, stage.as_mut().map(Stage::reborrow)) {
                Ok(reply) => match reply.status {
                    CommandStatus::Passed => return Ok(reply),
                    CommandStatus::Failed(Some(sense)) if sense.recovered() => return Ok(reply),
                    CommandStatus::Failed(Some(sense))
                        if sense.unit_attention() && core::mem::take(&mut attention_retry) => {}
                    CommandStatus::Failed(sense) => return Err(failed_status(sense)),
                },
                Err(TransportError::Recovered(_)) if core::mem::take(&mut recovery_retry) => {}
                Err(error) => return Err(self.fail(error)),
            }
        }
    }

    /// A transport error's status, the LUN marked failed when the reset recovery failed.
    fn fail(&mut self, error: TransportError) -> NtStatus {
        if let TransportError::ResetFailed(_) = error {
            self.failed = true;
        }
        error.status()
    }

    /// The probe's wait for the unit: TEST UNIT READY until it passes, retried (a delay apart)
    /// on UNIT ATTENTION and on NOT READY becoming ready, up to [`TUR_TRIES`]; once more after a
    /// recovered lost sync. No medium is STATUS_NO_MEDIA_IN_DEVICE; a unit never ready is
    /// STATUS_DEVICE_NOT_READY.
    fn wait_ready(&mut self) -> Result<Readiness, (Readiness, NtStatus)> {
        let mut seen = Readiness::default();
        let mut recovery_retry = true;
        while seen.tries < TUR_TRIES {
            if seen.tries > 0 {
                self.bot.pipe.delay_us(TUR_RETRY_DELAY_US);
            }
            seen.tries += 1;
            let sense = match self.bot.command(&cdb_test_unit_ready(), None) {
                Ok(Reply {
                    status: CommandStatus::Passed,
                    ..
                }) => return Ok(seen),
                Ok(Reply {
                    status: CommandStatus::Failed(sense),
                    ..
                }) => sense,
                Err(TransportError::Recovered(_)) if core::mem::take(&mut recovery_retry) => {
                    continue;
                }
                Err(error) => return Err((seen, self.fail(error))),
            };
            match sense {
                Some(sense) if sense.no_medium() => {
                    return Err((seen, STATUS_NO_MEDIA_IN_DEVICE));
                }
                Some(sense) if sense.unit_attention() => seen.unit_attentions += 1,
                Some(sense) if sense.becoming_ready() => seen.not_ready += 1,
                sense => return Err((seen, failed_status(sense))),
            }
        }
        Err((seen, STATUS_DEVICE_NOT_READY))
    }
}

impl<P: BulkPipe + Send> MscLun<P> {
    /// Run `run`'s sectors: the whole-sector/on-device checks, then one command per chunk of at
    /// most the pipe's max transfer, holding the gate throughout. A chunk the device answers
    /// with less than all of its data fails the run: no unread sector is returned as data.
    fn run(&self, lba: u64, mut run: Run<'_>) -> Result<(), NtStatus> {
        let info = self.info();
        let view: &[u8] = match &run {
            Run::Read(buffer) => buffer,
            Run::Write(buffer) => buffer,
        };
        check_request(&info, lba, view)?;
        let len = view.len();
        let _gate = self.gate.acquire();
        // SAFETY: the gate is held, so this is the only reach into the state.
        let state = unsafe { &mut *self.state.get() };
        if state.failed {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        let mut max = state.bot.pipe.max_transfer();
        max -= max % SECTOR_SIZE;
        // A pipe that cannot move a whole sector has no run to offer: refuse rather than loop
        // forever on a zero-length chunk.
        if max < SECTOR_SIZE {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        let mut done = 0usize;
        while done < len {
            let chunk = max.min(len - done);
            let count = (chunk / SECTOR_SIZE) as u16;
            let at = lba + (done / SECTOR_SIZE) as u64;
            // READ(10)/WRITE(10) carry a 32-bit LBA: a run whose last sector does not fit is
            // refused before the CDB goes out (overflow-safe: the addition cannot wrap u64 here
            // because check_request already bounded the run by the LUN's capacity).
            let end = at
                .checked_add(u64::from(count))
                .ok_or(STATUS_INVALID_PARAMETER)?;
            if end > u64::from(u32::MAX) + 1 {
                return Err(STATUS_INVALID_PARAMETER);
            }
            let (cdb, stage) = match &mut run {
                Run::Read(buffer) => (
                    cdb_read_10(at, count),
                    Stage::In(&mut buffer[done..done + chunk]),
                ),
                Run::Write(buffer) => (
                    cdb_write_10(at, count),
                    Stage::Out(&buffer[done..done + chunk]),
                ),
            };
            let reply = state.command(&cdb, Some(stage))?;
            if reply.transferred as usize != chunk || reply.residue != 0 {
                return Err(STATUS_IO_DEVICE_ERROR);
            }
            done += chunk;
        }
        Ok(())
    }
}

impl<P: BulkPipe> MscLun<P> {
    /// A LUN over `pipe`, at device `address`, with the interface's bulk endpoints. The
    /// capacity is 0 until [`MscLun::init`] probes it.
    pub fn new(pipe: P, address: u8, interface: MscInterface) -> Self {
        MscLun::adopted(pipe, address, interface, 0, false)
    }

    /// A LUN whose capacity and flags were probed already (over another pipe instance, at
    /// discovery): the registry-served LUN starts from the probed values.
    pub fn adopted(
        pipe: P,
        address: u8,
        interface: MscInterface,
        sectors: u64,
        read_only: bool,
    ) -> Self {
        MscLun {
            gate: SpinLock::new(),
            state: SyncCell::new(State {
                bot: Bot::new(pipe, interface),
                failed: false,
            }),
            address,
            sectors,
            read_only,
            readiness: Readiness::default(),
        }
    }

    /// Probe the LUN over its pipe: INQUIRY (it must report a direct-access device), TEST UNIT
    /// READY until the unit is ready ([`TUR_TRIES`] at most), READ CAPACITY(10) (whose block
    /// size must be 512). Sets the capacity. Err with the transport's or the device's status
    /// when any step fails.
    pub fn init(&mut self) -> Result<(), NtStatus> {
        // SAFETY: before the LUN is shared, `self` is the only reach into the state.
        let state = unsafe { &mut *self.state.get() };

        let mut inquiry = [0u8; INQUIRY_LEN];
        let reply = state.command(
            &cdb_inquiry(INQUIRY_LEN as u8),
            Some(Stage::In(&mut inquiry)),
        )?;
        if reply.transferred < INQUIRY_MIN {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        if inquiry[0] & 0x1F != INQUIRY_DIRECT_ACCESS {
            return Err(STATUS_INVALID_DEVICE_REQUEST);
        }

        let waited = state.wait_ready();
        self.readiness = match waited {
            Ok(seen) | Err((seen, _)) => seen,
        };
        waited.map_err(|(_, status)| status)?;

        let mut capacity = [0u8; CAPACITY_LEN];
        let reply = state.command(&cdb_read_capacity_10(), Some(Stage::In(&mut capacity)))?;
        if (reply.transferred as usize) < CAPACITY_LEN {
            return Err(STATUS_IO_DEVICE_ERROR);
        }
        let last_lba = u32::from_be_bytes(capacity[0..4].try_into().unwrap());
        let block_size = u32::from_be_bytes(capacity[4..8].try_into().unwrap());
        if block_size as usize != SECTOR_SIZE {
            return Err(STATUS_INVALID_DEVICE_REQUEST);
        }
        self.sectors = u64::from(last_lba) + 1;
        Ok(())
    }

    /// The LUN's address on the bus (for the reports).
    pub fn address(&self) -> u8 {
        self.address
    }

    /// What the probe's TEST UNIT READY loop saw (for the reports).
    pub fn readiness(&self) -> Readiness {
        self.readiness
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::super::bot::{CBW_LEN, CBW_SIGNATURE};
    use super::super::fake::{FakeDevice, INTERFACE};
    use super::super::pipe::ControlRequest;
    use super::super::sense::{Sense, KEY_DATA_PROTECT, KEY_MEDIUM_ERROR, KEY_UNIT_ATTENTION};
    use super::super::{
        OP_INQUIRY,
        OP_READ_10,
        OP_READ_CAPACITY_10,
        OP_REQUEST_SENSE,
        OP_TEST_UNIT_READY,
        OP_WRITE_10,
    };
    use super::*;
    use crate::status::{STATUS_DEVICE_DATA_ERROR, STATUS_IO_TIMEOUT};

    /// The probe's commands against a device just powered on: INQUIRY, TEST UNIT READY (UNIT
    /// ATTENTION), REQUEST SENSE, TEST UNIT READY, READ CAPACITY(10).
    const PROBE: [u8; 5] = [
        OP_INQUIRY,
        OP_TEST_UNIT_READY,
        OP_REQUEST_SENSE,
        OP_TEST_UNIT_READY,
        OP_READ_CAPACITY_10,
    ];

    /// A probed LUN over a freshly powered-on device: 64 sectors, a 1024-byte max transfer.
    fn lun_with_fake() -> MscLun<FakeDevice> {
        let mut lun = MscLun::new(FakeDevice::new(64, 1024), 3, INTERFACE);
        lun.init().expect("the fake disk answers the probe");
        lun
    }

    /// Run `f` on the LUN's device, holding its gate (the tests are single-threaded, and no
    /// read/write runs inside).
    fn with_pipe<R>(lun: &MscLun<FakeDevice>, f: impl FnOnce(&mut FakeDevice) -> R) -> R {
        let _gate = lun.gate.acquire();
        // SAFETY: the gate is held, so this is the only reach into the state.
        let state = unsafe { &mut *lun.state.get() };
        f(&mut state.bot.pipe)
    }

    /// The probe runs INQUIRY, TEST UNIT READY past the power-on UNIT ATTENTION, READ
    /// CAPACITY(10), and reports the LUN as a removable USB disk of 512-byte sectors.
    #[test]
    fn the_probe_pins_the_luns_description() {
        let lun = lun_with_fake();
        assert_eq!(
            lun.info(),
            DeviceInfo {
                kind: DeviceKind::Disk,
                bus: BusType::Usb,
                sector_size: 512,
                sectors: 64,
                removable: true,
                read_only: false,
            }
        );
        assert_eq!(with_pipe(&lun, |dev| dev.ops()), PROBE);
        assert_eq!(
            lun.readiness(),
            Readiness {
                tries: 2,
                unit_attentions: 1,
                not_ready: 0
            }
        );
        assert_eq!(
            with_pipe(&lun, |dev| dev.delays.clone()),
            [TUR_RETRY_DELAY_US]
        );
    }

    /// A device spinning up: TEST UNIT READY is retried through the UNIT ATTENTION and the NOT
    /// READY "becoming ready" answers, a real delay apart, until it passes.
    #[test]
    fn the_probe_waits_for_a_unit_becoming_ready() {
        let mut dev = FakeDevice::new(64, 1024);
        dev.becoming_ready = 4;
        let mut lun = MscLun::new(dev, 3, INTERFACE);
        assert_eq!(lun.init(), Ok(()));
        assert_eq!(
            lun.readiness(),
            Readiness {
                tries: 6,
                unit_attentions: 1,
                not_ready: 4
            }
        );
        let (delays, now) = with_pipe(&lun, |dev| (dev.delays.clone(), dev.now_us));
        assert_eq!(delays, [TUR_RETRY_DELAY_US; 5]);
        assert_eq!(now, 5 * u64::from(TUR_RETRY_DELAY_US));

        // A unit that never becomes ready: the tries are bounded.
        let mut dev = FakeDevice::new(64, 1024);
        dev.becoming_ready = u32::MAX;
        let mut lun = MscLun::new(dev, 3, INTERFACE);
        assert_eq!(lun.init(), Err(STATUS_DEVICE_NOT_READY));
        assert_eq!(lun.readiness().tries, TUR_TRIES);
    }

    /// A card reader with no card: "medium not present" ends the probe as no media at once.
    #[test]
    fn the_probe_reports_no_medium() {
        let mut dev = FakeDevice::new(64, 1024);
        dev.no_medium = true;
        let mut lun = MscLun::new(dev, 3, INTERFACE);
        assert_eq!(lun.init(), Err(STATUS_NO_MEDIA_IN_DEVICE));
        // The UNIT ATTENTION, then the no-medium answer: two tries, no more.
        assert_eq!(lun.readiness().tries, 2);
    }

    /// A short INQUIRY (5 of 36 bytes) is enough for the probe, and its CSW does not confuse
    /// the commands after it.
    #[test]
    fn the_probe_takes_a_short_inquiry() {
        let mut dev = FakeDevice::new(64, 1024);
        dev.inquiry_len = 5;
        let mut lun = MscLun::new(dev, 3, INTERFACE);
        assert_eq!(lun.init(), Ok(()));
        assert_eq!(lun.info().sectors, 64);
        assert!(with_pipe(&lun, |dev| dev.controls.is_empty()));
    }

    /// A read round-trips through the BOT transaction, and a run wider than the pipe's max
    /// transfer splits into one command per chunk.
    #[test]
    fn a_read_round_trips_through_the_cbw_data_csw() {
        let lun = lun_with_fake();
        let mut buffer = [0u8; 4 * SECTOR_SIZE];
        assert_eq!(lun.read(10, &mut buffer), Ok(()));
        for (n, sector) in buffer.chunks(SECTOR_SIZE).enumerate() {
            assert!(
                sector.iter().all(|&b| b == (10 + n) as u8),
                "sector {} of the run",
                10 + n
            );
        }
        // Two commands went out for the 4-sector run (1024-byte max transfer): READ(10) of
        // 2 sectors at LBA 10, then at LBA 12.
        let cbws: Vec<Vec<u8>> = with_pipe(&lun, |pipe| {
            pipe.sent
                .iter()
                .filter(|p| p.len() == CBW_LEN && p[0..4] == CBW_SIGNATURE.to_le_bytes())
                .cloned()
                .collect()
        });
        // The probe's five CBWs plus the two read CBWs.
        assert_eq!(cbws.len(), 7);
        let read1 = &cbws[5];
        assert_eq!(read1[15], OP_READ_10);
        assert_eq!(&read1[17..21], &10u32.to_be_bytes());
        assert_eq!(&read1[22..24], &2u16.to_be_bytes());
        assert_eq!(
            u32::from_le_bytes(read1[8..12].try_into().unwrap()) as usize,
            2 * SECTOR_SIZE
        );
        assert_eq!(read1[12], 0x80, "data-in flag");
        let read2 = &cbws[6];
        assert_eq!(&read2[17..21], &12u32.to_be_bytes());
        assert_eq!(&read2[22..24], &2u16.to_be_bytes());

        // A pipe whose max transfer is one sector splits a three-sector run into three
        // one-sector commands, and the data still lands right.
        let mut lun = MscLun::new(FakeDevice::new(64, SECTOR_SIZE), 3, INTERFACE);
        lun.init().unwrap();
        let mut buffer = [0u8; 3 * SECTOR_SIZE];
        assert_eq!(lun.read(0, &mut buffer), Ok(()));
        assert!(buffer[..SECTOR_SIZE].iter().all(|&b| b == 0));
        assert!(buffer[SECTOR_SIZE..2 * SECTOR_SIZE].iter().all(|&b| b == 1));
        assert!(buffer[2 * SECTOR_SIZE..].iter().all(|&b| b == 2));
    }

    /// The CBW the pipe saw is byte-exact: signature, tag, data length, the data-in flag, the
    /// LUN, the CDB length, and the READ(10) CDB with its big-endian LBA and count.
    #[test]
    fn the_reads_cbw_is_byte_exact() {
        let lun = lun_with_fake();
        with_pipe(&lun, |pipe| pipe.sent.clear());
        let mut buffer = [0u8; 2 * SECTOR_SIZE];
        assert_eq!(lun.read(0x21, &mut buffer), Ok(()));
        let cbw = with_pipe(&lun, |pipe| pipe.sent[0].clone());
        assert_eq!(
            cbw,
            vec![
                0x55, 0x53, 0x42, 0x43, // "USBC"
                0x06, 0x00, 0x00, 0x00, // tag 6 (the probe's five commands took 1..=5)
                0x00, 0x04, 0x00, 0x00, // 1024 bytes of data
                0x80, // data-in
                0x00, // LUN
                0x0A, // CDB length
                0x28, 0x00, 0x00, 0x00, 0x00, 0x21, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00,
            ]
        );
        // Only the CBW went out; the CSW came up the IN endpoint and was consumed, and the
        // data stage landed in the buffer (the fake's sectors 0x21 and 0x22).
        assert_eq!(with_pipe(&lun, |pipe| pipe.sent.len()), 1);
        assert!(!with_pipe(&lun, |pipe| pipe.csw_queued()));
        assert!(buffer[..SECTOR_SIZE].iter().all(|&b| b == 0x21));
        assert!(buffer[SECTOR_SIZE..].iter().all(|&b| b == 0x22));
    }

    /// A write round-trips: the CBW carries the write CDB with the data-out flag clear, the
    /// data stage goes down the OUT endpoint, and a read back returns the written bytes.
    #[test]
    fn a_write_round_trips_through_the_pipe() {
        let lun = lun_with_fake();
        let data = [0xABu8; 2 * SECTOR_SIZE];
        assert_eq!(lun.write(5, &data), Ok(()));
        let (write_cbw, data_stage) = with_pipe(&lun, |pipe| {
            let cbw = pipe
                .sent
                .iter()
                .find(|p| p.len() == CBW_LEN && p[15] == OP_WRITE_10)
                .expect("a WRITE(10) CBW went out")
                .clone();
            let stage = pipe
                .sent
                .iter()
                .find(|p| p.len() == 2 * SECTOR_SIZE && p[0] == 0xAB)
                .expect("the data stage went out")
                .clone();
            (cbw, stage)
        });
        assert_eq!(write_cbw[12], 0x00, "data-out flag clear");
        assert_eq!(
            u32::from_le_bytes(write_cbw[8..12].try_into().unwrap()) as usize,
            2 * SECTOR_SIZE
        );
        assert_eq!(&write_cbw[17..21], &5u32.to_be_bytes());
        assert_eq!(&write_cbw[22..24], &2u16.to_be_bytes());
        assert_eq!(data_stage.len(), 2 * SECTOR_SIZE);
        let mut buffer = [0u8; 2 * SECTOR_SIZE];
        assert_eq!(lun.read(5, &mut buffer), Ok(()));
        assert_eq!(&buffer[..], &data[..]);
    }

    /// A run that leaves the device is refused before any pipe traffic.
    #[test]
    fn an_off_device_run_is_refused_before_any_io() {
        let lun = lun_with_fake();
        with_pipe(&lun, |pipe| pipe.sent.clear());
        let mut buffer = [0u8; 2 * SECTOR_SIZE];
        assert_eq!(
            lun.read(63, &mut buffer),
            Err(STATUS_INVALID_PARAMETER),
            "sector 63 + 2 leaves the 64-sector LUN"
        );
        assert_eq!(
            lun.write(64, &buffer),
            Err(STATUS_INVALID_PARAMETER),
            "write past the end too"
        );
        assert!(
            with_pipe(&lun, |pipe| pipe.sent.is_empty()),
            "no CBW went out"
        );
    }

    /// A pipe whose max transfer is below one sector is refused with the device-error status
    /// before any command goes out — the run would otherwise chunk to zero and spin.
    #[test]
    fn a_pipe_that_cannot_move_a_sector_is_refused() {
        let mut lun = MscLun::new(FakeDevice::new(64, 256), 3, INTERFACE);
        lun.init().expect("the probe's small stages fit");
        with_pipe(&lun, |pipe| pipe.sent.clear());
        let mut buffer = [0u8; SECTOR_SIZE];
        assert_eq!(lun.read(0, &mut buffer), Err(STATUS_IO_DEVICE_ERROR));
        assert_eq!(
            lun.write(0, &buffer),
            Err(STATUS_IO_DEVICE_ERROR),
            "the write path too"
        );
        assert!(
            with_pipe(&lun, |pipe| pipe.sent.is_empty()),
            "no CBW went out"
        );
    }

    /// A LUN whose capacity runs past the 32-bit LBA field of READ(10)/WRITE(10): runs that
    /// stay inside it go out, runs past it are refused with STATUS_INVALID_PARAMETER before
    /// any pipe traffic.
    #[test]
    fn a_run_past_the_32_bit_lba_field_is_refused() {
        let mut dev = FakeDevice::new(64, 1024);
        dev.unit_attention = false;
        let lun = MscLun::adopted(dev, 3, INTERFACE, u64::from(u32::MAX) + 10, false);
        let mut buffer = [0u8; 2 * SECTOR_SIZE];
        // LBA 0xFFFFFFFF with one sector ends exactly at 2^32: allowed, and the CDB goes out
        // with the full 32-bit LBA.
        assert_eq!(
            lun.read(u64::from(u32::MAX), &mut buffer[..SECTOR_SIZE]),
            Ok(())
        );
        let cbws = with_pipe(&lun, |pipe| pipe.cbws());
        assert_eq!(cbws.len(), 1);
        assert_eq!(&cbws[0].cdb[2..6], &u32::MAX.to_be_bytes());

        with_pipe(&lun, |pipe| pipe.sent.clear());
        // One sector past the field (LBA 2^32): refused before any I/O.
        assert_eq!(
            lun.read(u64::from(u32::MAX) + 1, &mut buffer[..SECTOR_SIZE]),
            Err(STATUS_INVALID_PARAMETER)
        );
        // Two sectors at the last representable LBA run past the field: refused too.
        assert_eq!(
            lun.read(u64::from(u32::MAX), &mut buffer),
            Err(STATUS_INVALID_PARAMETER)
        );
        assert!(
            with_pipe(&lun, |pipe| pipe.sent.is_empty()),
            "no CBW went out for the refused runs"
        );
    }

    /// A READ the device answers with a UNIT ATTENTION (a medium change, say) is sent once more
    /// and succeeds; a second UNIT ATTENTION in a row fails it.
    #[test]
    fn a_unit_attention_is_retried_once() {
        let lun = lun_with_fake();
        with_pipe(&lun, |dev| {
            dev.sent.clear();
            dev.unit_attention = true;
        });
        let mut buffer = [0u8; SECTOR_SIZE];
        assert_eq!(lun.read(7, &mut buffer), Ok(()));
        assert!(buffer.iter().all(|&b| b == 7));
        assert_eq!(
            with_pipe(&lun, |dev| dev.ops()),
            [OP_READ_10, OP_REQUEST_SENSE, OP_READ_10]
        );

        with_pipe(&lun, |dev| {
            dev.unit_attention = true;
            dev.fail_next = Some(Sense::new(KEY_UNIT_ATTENTION, 0x28, 0));
        });
        assert_eq!(lun.read(7, &mut buffer), Err(STATUS_IO_DEVICE_ERROR));
    }

    /// A MEDIUM ERROR is not retried: the read fails with the data error after one command and
    /// its REQUEST SENSE. A write the medium refuses (DATA PROTECT) is write protected.
    #[test]
    fn a_medium_error_is_not_retried() {
        let lun = lun_with_fake();
        with_pipe(&lun, |dev| {
            dev.sent.clear();
            dev.fail_next = Some(Sense::new(KEY_MEDIUM_ERROR, 0x11, 0));
        });
        let mut buffer = [0u8; SECTOR_SIZE];
        assert_eq!(lun.read(0, &mut buffer), Err(STATUS_DEVICE_DATA_ERROR));
        assert_eq!(
            with_pipe(&lun, |dev| dev.ops()),
            [OP_READ_10, OP_REQUEST_SENSE]
        );
        with_pipe(&lun, |dev| {
            dev.fail_next = Some(Sense::new(KEY_DATA_PROTECT, 0x27, 0))
        });
        assert_eq!(lun.write(0, &buffer), Err(STATUS_MEDIA_WRITE_PROTECTED));
        assert_eq!(lun.read(0, &mut buffer), Ok(()), "the LUN carries on");
    }

    /// A READ that loses sync (a phase error, a timeout) is sent once more after the reset
    /// recovery and succeeds; two in a row fail it with the cause's status, the LUN still
    /// usable.
    #[test]
    fn a_lost_sync_is_retried_once_after_recovery() {
        let lun = lun_with_fake();
        with_pipe(&lun, |dev| dev.phase_error_next = true);
        let mut buffer = [0u8; SECTOR_SIZE];
        assert_eq!(lun.read(9, &mut buffer), Ok(()));
        assert!(buffer.iter().all(|&b| b == 9));
        assert_eq!(with_pipe(&lun, |dev| dev.controls.len()), 3);

        with_pipe(&lun, |dev| dev.time_out_in = 2);
        assert_eq!(lun.read(9, &mut buffer), Err(STATUS_IO_TIMEOUT));
        assert_eq!(
            with_pipe(&lun, |dev| dev.controls.len()),
            9,
            "two recoveries"
        );
        assert_eq!(lun.read(9, &mut buffer), Ok(()));
    }

    /// A READ whose data stage comes back short with a good CSW (a residue) fails: the block
    /// layer gets no unread sector as data. The next read is not confused.
    #[test]
    fn a_short_read_fails_the_run() {
        let lun = lun_with_fake();
        with_pipe(&lun, |dev| dev.read_short_by = SECTOR_SIZE);
        let mut buffer = [0u8; 2 * SECTOR_SIZE];
        assert_eq!(lun.read(0, &mut buffer), Err(STATUS_IO_DEVICE_ERROR));
        with_pipe(&lun, |dev| dev.read_short_by = 0);
        assert_eq!(lun.read(0, &mut buffer), Ok(()));
        assert!(with_pipe(&lun, |dev| dev.controls.is_empty()));
    }

    /// A reset recovery that fails marks the LUN failed: the command fails, and later reads and
    /// writes fail at once, with no traffic and no time spent.
    #[test]
    fn a_failed_recovery_fails_the_lun_fast() {
        let lun = lun_with_fake();
        with_pipe(&lun, |dev| {
            dev.phase_error_next = true;
            dev.refuse_reset = true;
        });
        let mut buffer = [0u8; SECTOR_SIZE];
        assert_eq!(lun.read(0, &mut buffer), Err(STATUS_IO_DEVICE_ERROR));
        assert_eq!(
            with_pipe(&lun, |dev| dev.controls.clone()),
            [ControlRequest::bulk_only_reset(0)]
        );
        let (sent, now) = with_pipe(&lun, |dev| (dev.sent.len(), dev.now_us));
        assert_eq!(lun.read(0, &mut buffer), Err(STATUS_IO_DEVICE_ERROR));
        assert_eq!(lun.write(0, &buffer), Err(STATUS_IO_DEVICE_ERROR));
        assert_eq!(
            with_pipe(&lun, |dev| (dev.sent.len(), dev.now_us)),
            (sent, now)
        );
    }

    /// The probe's first CBW stalls (the device's endpoints halted): the recovery clears them
    /// and the INQUIRY goes out again; a device whose reset fails too fails the probe.
    #[test]
    fn the_probe_recovers_from_a_stalled_cbw() {
        let mut dev = FakeDevice::new(64, 1024);
        dev.halted_out = true;
        let mut lun = MscLun::new(dev, 3, INTERFACE);
        assert_eq!(lun.init(), Ok(()));
        assert_eq!(
            with_pipe(&lun, |dev| dev.ops()[..2].to_vec()),
            [OP_INQUIRY; 2]
        );

        let mut dev = FakeDevice::new(64, 1024);
        dev.halted_out = true;
        dev.refuse_reset = true;
        let mut lun = MscLun::new(dev, 3, INTERFACE);
        assert_eq!(lun.init(), Err(STATUS_IO_DEVICE_ERROR));
        assert_eq!(with_pipe(&lun, |dev| dev.ops()), [OP_INQUIRY]);
    }
}
