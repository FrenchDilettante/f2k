//! The mass-storage LUN as a block device: [`MscLun`] runs the BOT transactions over a
//! [`super::BulkPipe`] and serves whole 512-byte sectors through
//! [`crate::block::BlockDevice`], so the block registry treats a USB key like any other disk.
//!
//! The LUN is a shared static once discovered, so `read`/`write` take `&self` and serialize
//! through a spin gate: the pipe and the CBW tag counter live behind it, while the capacity
//! and flags [`MscLun::init`] probed are plain fields, set before the LUN is shared.

use super::{
    cdb_inquiry,
    cdb_read_10,
    cdb_read_capacity_10,
    cdb_test_unit_ready,
    cdb_write_10,
    run_command,
    BulkPipe,
    MscInterface,
    Stage,
    INQUIRY_DIRECT_ACCESS,
};
use crate::block::{check_request, BlockDevice, BusType, DeviceInfo, DeviceKind};
use crate::status::{
    NtStatus,
    STATUS_INVALID_DEVICE_REQUEST,
    STATUS_INVALID_PARAMETER,
    STATUS_IO_DEVICE_ERROR,
    STATUS_MEDIA_WRITE_PROTECTED,
};
use crate::sync::spin::SpinLock;
use crate::sync::SyncCell;

/// The LUN's sector size: the transparent command set's block size this slice serves.
pub const SECTOR_SIZE: usize = 512;

/// The INQUIRY data's size the probe asks for.
const INQUIRY_LEN: usize = 36;

/// The state the spin gate guards: the pipe and the CBW tag counter.
struct State<P> {
    pipe: P,
    tag: u32,
}

impl<P> State<P> {
    /// The next CBW tag.
    fn next_tag(&mut self) -> u32 {
        self.tag = self.tag.wrapping_add(1);
        self.tag
    }
}

/// One USB mass-storage logical unit: a removable disk of 512-byte sectors over a bulk pipe.
pub struct MscLun<P> {
    /// The gate serializing the pipe's use: one BOT transaction at a time.
    gate: SpinLock,
    /// The pipe and the tag counter, reached only while the gate is held.
    state: SyncCell<State<P>>,
    /// The device's address (for the reports).
    address: u8,
    /// The MSC interface's bulk endpoints, from the configuration descriptor.
    interface: MscInterface,
    /// Sectors on the LUN, probed by [`MscLun::init`].
    sectors: u64,
    /// Whether the LUN refuses writes (probed).
    read_only: bool,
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

    /// Read the run, one BOT transaction per chunk of at most the pipe's max transfer.
    fn read(&self, lba: u64, buffer: &mut [u8]) -> Result<(), NtStatus> {
        self.run(lba, Run::Read(buffer))
    }

    /// Write the run, the same chunking with the data stage out.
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

impl<P: BulkPipe + Send> MscLun<P> {
    /// Run `run`'s sectors: the whole-sector/on-device checks, then one BOT transaction per
    /// chunk of at most the pipe's max transfer, holding the gate throughout.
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
        let mut max = state.pipe.max_transfer();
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
            let tag = state.next_tag();
            let cdb = match &run {
                Run::Read(_) => cdb_read_10(at, count),
                Run::Write(_) => cdb_write_10(at, count),
            };
            let stage = match &mut run {
                Run::Read(buffer) => Stage::In(&mut buffer[done..done + chunk]),
                Run::Write(buffer) => Stage::Out(&buffer[done..done + chunk]),
            };
            run_command(
                &mut state.pipe,
                self.interface.ep_out,
                self.interface.ep_in,
                tag,
                &cdb,
                Some(stage),
            )?;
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
            state: SyncCell::new(State { pipe, tag: 0 }),
            address,
            interface,
            sectors,
            read_only,
        }
    }

    /// Probe the LUN over its pipe: INQUIRY (it must report a direct-access device), TEST UNIT
    /// READY, READ CAPACITY(10) (whose block size must be 512). Sets the capacity. Err with
    /// the transport's or the device's status when any step fails.
    pub fn init(&mut self) -> Result<(), NtStatus> {
        // SAFETY: before the LUN is shared, `self` is the only reach into the state.
        let state = unsafe { &mut *self.state.get() };
        let (ep_out, ep_in) = (self.interface.ep_out, self.interface.ep_in);

        let mut inquiry = [0u8; INQUIRY_LEN];
        let cdb = cdb_inquiry(INQUIRY_LEN as u8);
        let tag = state.next_tag();
        run_command(
            &mut state.pipe,
            ep_out,
            ep_in,
            tag,
            &cdb,
            Some(Stage::In(&mut inquiry)),
        )?;
        if inquiry[0] & 0x1F != INQUIRY_DIRECT_ACCESS {
            return Err(STATUS_INVALID_DEVICE_REQUEST);
        }

        let cdb = cdb_test_unit_ready();
        let tag = state.next_tag();
        run_command(&mut state.pipe, ep_out, ep_in, tag, &cdb, None)?;

        let mut capacity = [0u8; 8];
        let cdb = cdb_read_capacity_10();
        let tag = state.next_tag();
        run_command(
            &mut state.pipe,
            ep_out,
            ep_in,
            tag,
            &cdb,
            Some(Stage::In(&mut capacity)),
        )?;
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
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::vec::Vec;

    use super::super::{
        run_command,
        BulkPipe,
        Cbw,
        PipeError,
        Stage,
        CBW_LEN,
        CBW_SIGNATURE,
        CSW_LEN,
        CSW_SIGNATURE,
        CSW_STATUS_FAILED,
        CSW_STATUS_GOOD,
        OP_INQUIRY,
        OP_READ_10,
        OP_READ_CAPACITY_10,
        OP_REQUEST_SENSE,
        OP_TEST_UNIT_READY,
        OP_WRITE_10,
    };
    use super::*;
    use crate::status::{STATUS_INVALID_PARAMETER, STATUS_IO_DEVICE_ERROR};

    /// A fake bulk pipe with an in-memory disk behind it: it parses the CBWs that come down
    /// the OUT endpoint, answers the data stage and the CSW on the IN one, and applies WRITE(10)
    /// data stages to the image. Every packet sent is recorded for the byte-exact pins.
    struct FakePipe {
        image: Vec<u8>,
        sectors: u64,
        max: usize,
        ep_out: u8,
        ep_in: u8,
        sent: Vec<Vec<u8>>,
        /// The data stage the next bulk-IN serves, then the CSW.
        responses: VecDeque<Vec<u8>>,
        csw: Option<[u8; CSW_LEN]>,
        /// Scripted fault on the next pipe call.
        fault: Option<PipeError>,
        /// Scripted CSW status override for the next command (None = good).
        csw_status: Option<u8>,
        /// A corrupted CSW signature for the next CSW.
        corrupt_csw: bool,
        /// A short data stage: the next bulk-IN data moves fewer bytes than asked.
        short_data: bool,
    }

    impl FakePipe {
        /// A pipe over a `sectors`-sector image whose sector n is filled with byte n.
        fn new(sectors: u64, max: usize) -> Self {
            let mut image = vec![0u8; sectors as usize * SECTOR_SIZE];
            for (n, sector) in image.chunks_mut(SECTOR_SIZE).enumerate() {
                sector.fill(n as u8);
            }
            FakePipe {
                image,
                sectors,
                max,
                ep_out: 0x01,
                ep_in: 0x81,
                sent: Vec::new(),
                responses: VecDeque::new(),
                csw: None,
                fault: None,
                csw_status: None,
                corrupt_csw: false,
                short_data: false,
            }
        }

        /// Run one CBW against the fake disk: queue the data-stage response (when the command
        /// has one) and the CSW.
        fn run_cbw(&mut self, bytes: &[u8]) {
            let cbw = Cbw {
                tag: u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
                data_len: u32::from_le_bytes(bytes[8..12].try_into().unwrap()),
                data_in: bytes[12] & 0x80 != 0,
                lun: bytes[13],
                cdb: bytes[15..31].try_into().unwrap(),
                cdb_len: bytes[14],
            };
            let op = cbw.cdb[0];
            let failed = self.csw_status == Some(CSW_STATUS_FAILED);
            match op {
                OP_TEST_UNIT_READY => {}
                OP_REQUEST_SENSE => {
                    let mut sense = [0u8; 18];
                    sense[0] = 0x70; // current errors
                    sense[2] = 0x05; // sense key: illegal request
                    sense[7] = 18 - 8;
                    self.responses.push_back(sense.to_vec());
                }
                OP_INQUIRY => {
                    let mut inquiry = [0u8; 36];
                    inquiry[0] = INQUIRY_DIRECT_ACCESS;
                    inquiry[4] = 36 - 5;
                    self.responses.push_back(inquiry.to_vec());
                }
                OP_READ_CAPACITY_10 => {
                    let mut cap = [0u8; 8];
                    cap[..4].copy_from_slice(&((self.sectors - 1) as u32).to_be_bytes());
                    cap[4..].copy_from_slice(&(SECTOR_SIZE as u32).to_be_bytes());
                    self.responses.push_back(cap.to_vec());
                }
                OP_READ_10 => {
                    let lba = u32::from_be_bytes(cbw.cdb[2..6].try_into().unwrap()) as u64;
                    let count = u16::from_be_bytes(cbw.cdb[7..9].try_into().unwrap()) as usize;
                    // The fake's image is small: serve any LBA modulo it.
                    let start = (lba % self.sectors) as usize * SECTOR_SIZE;
                    let mut data = self.image[start..start + count * SECTOR_SIZE].to_vec();
                    if self.short_data {
                        data.truncate(data.len() - 1);
                    }
                    self.responses.push_back(data);
                }
                OP_WRITE_10 => {
                    // The data stage comes as the next bulk-OUT; the CSW after it.
                }
                _ => {}
            }
            if op != OP_WRITE_10 {
                let status = self.csw_status.unwrap_or(CSW_STATUS_GOOD);
                let mut csw = [0u8; CSW_LEN];
                csw[0..4].copy_from_slice(&CSW_SIGNATURE.to_le_bytes());
                csw[4..8].copy_from_slice(&cbw.tag.to_le_bytes());
                // The sense fetch itself always succeeds, as a real device's does.
                csw[12] = if op == OP_REQUEST_SENSE {
                    CSW_STATUS_GOOD
                } else if failed {
                    CSW_STATUS_FAILED
                } else {
                    status
                };
                if self.corrupt_csw {
                    csw[0] = 0x00;
                }
                self.csw = Some(csw);
            }
        }
    }

    impl BulkPipe for FakePipe {
        fn max_transfer(&self) -> usize {
            self.max
        }

        fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError> {
            assert_eq!(ep, self.ep_out, "the CBW/data goes down the OUT endpoint");
            self.sent.push(data.to_vec());
            // A scripted fault: the packet went out, then the endpoint stalled/failed.
            if let Some(fault) = self.fault.take() {
                return Err(fault);
            }
            if data.len() == CBW_LEN && data[0..4] == CBW_SIGNATURE.to_le_bytes() {
                self.run_cbw(data);
            } else {
                // A WRITE(10) data stage: apply it to the image. The CBW that asked for it is
                // the last CBW sent.
                let cbw = &self.sent[self.sent.len() - 2];
                let lba = u32::from_be_bytes(cbw[15 + 2..15 + 6].try_into().unwrap()) as u64;
                let start = (lba % self.sectors) as usize * SECTOR_SIZE;
                self.image[start..start + data.len()].copy_from_slice(data);
                let mut csw = [0u8; CSW_LEN];
                csw[0..4].copy_from_slice(&CSW_SIGNATURE.to_le_bytes());
                csw[4..8].copy_from_slice(&cbw[4..8]);
                csw[12] = self.csw_status.unwrap_or(CSW_STATUS_GOOD);
                self.csw = Some(csw);
            }
            Ok(data.len() as u32)
        }

        fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError> {
            assert_eq!(ep, self.ep_in, "the data/CSW come up the IN endpoint");
            if let Some(fault) = self.fault.take() {
                return Err(fault);
            }
            if let Some(response) = self.responses.pop_front() {
                let len = response.len().min(buffer.len());
                buffer[..len].copy_from_slice(&response[..len]);
                return Ok(len as u32);
            }
            let csw = self.csw.take().expect("a CSW follows every command");
            buffer[..CSW_LEN].copy_from_slice(&csw);
            Ok(CSW_LEN as u32)
        }
    }

    fn interface() -> MscInterface {
        MscInterface {
            number: 0,
            ep_out: 0x01,
            ep_in: 0x81,
            max_packet: 64,
        }
    }

    /// A probed LUN over a fresh fake pipe: 64 sectors, a 1024-byte max transfer.
    fn lun_with_fake() -> MscLun<FakePipe> {
        let mut lun = MscLun::new(FakePipe::new(64, 1024), 3, interface());
        lun.init().expect("the fake disk answers the probe");
        lun
    }

    /// Run `f` on the LUN's pipe, holding its gate (the tests are single-threaded, and no
    /// read/write runs inside).
    fn with_pipe<R>(lun: &MscLun<FakePipe>, f: impl FnOnce(&mut FakePipe) -> R) -> R {
        let _gate = lun.gate.acquire();
        // SAFETY: the gate is held, so this is the only reach into the state.
        let state = unsafe { &mut *lun.state.get() };
        f(&mut state.pipe)
    }

    /// The probe runs INQUIRY, TEST UNIT READY, READ CAPACITY(10) and reports the LUN as a
    /// removable USB disk of 512-byte sectors.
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
        // The probe's three CBWs plus the two read CBWs.
        assert_eq!(cbws.len(), 5);
        let read1 = &cbws[3];
        assert_eq!(read1[15], OP_READ_10);
        assert_eq!(&read1[17..21], &10u32.to_be_bytes());
        assert_eq!(&read1[22..24], &2u16.to_be_bytes());
        assert_eq!(
            u32::from_le_bytes(read1[8..12].try_into().unwrap()) as usize,
            2 * SECTOR_SIZE
        );
        assert_eq!(read1[12], 0x80, "data-in flag");
        let read2 = &cbws[4];
        assert_eq!(&read2[17..21], &12u32.to_be_bytes());
        assert_eq!(&read2[22..24], &2u16.to_be_bytes());

        // A pipe whose max transfer is one sector splits a three-sector run into three
        // one-sector commands, and the data still lands right.
        let mut lun = MscLun::new(FakePipe::new(64, SECTOR_SIZE), 3, interface());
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
        let mut lun = MscLun::new(FakePipe::new(64, 1024), 3, interface());
        lun.init().unwrap();
        with_pipe(&lun, |pipe| pipe.sent.clear());
        let mut buffer = [0u8; 2 * SECTOR_SIZE];
        {
            let _gate = lun.gate.acquire();
            // SAFETY: the gate is held, so this is the only reach into the state.
            let state = unsafe { &mut *lun.state.get() };
            let cdb = cdb_read_10(0x21, 2);
            let tag = state.next_tag();
            run_command(
                &mut state.pipe,
                0x01,
                0x81,
                tag,
                &cdb,
                Some(Stage::In(&mut buffer)),
            )
            .unwrap();
        }
        let cbw = with_pipe(&lun, |pipe| pipe.sent[0].clone());
        assert_eq!(cbw.len(), CBW_LEN);
        assert_eq!(
            cbw,
            vec![
                0x55, 0x53, 0x42, 0x43, // "USBC"
                0x04, 0x00, 0x00, 0x00, // tag 4 (the probe's three commands took 1..=3)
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
        assert!(with_pipe(&lun, |pipe| pipe.csw.is_none()));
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
        let (write_cbw, data_stage, image) = with_pipe(&lun, |pipe| {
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
            (cbw, stage, pipe.image.clone())
        });
        assert_eq!(write_cbw[12], 0x00, "data-out flag clear");
        assert_eq!(
            u32::from_le_bytes(write_cbw[8..12].try_into().unwrap()) as usize,
            2 * SECTOR_SIZE
        );
        assert_eq!(&write_cbw[17..21], &5u32.to_be_bytes());
        assert_eq!(&write_cbw[22..24], &2u16.to_be_bytes());
        assert_eq!(data_stage.len(), 2 * SECTOR_SIZE);
        assert_eq!(&image[5 * SECTOR_SIZE..7 * SECTOR_SIZE], &data[..]);

        // Read the sectors back through a LUN over the same image.
        let mut pipe2 = FakePipe::new(64, 1024);
        pipe2.image.copy_from_slice(&image);
        let mut lun2 = MscLun::new(pipe2, 3, interface());
        lun2.init().unwrap();
        let mut buffer = [0u8; 2 * SECTOR_SIZE];
        assert_eq!(lun2.read(5, &mut buffer), Ok(()));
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
        assert_eq!(
            with_pipe(&lun, |pipe| pipe.sent.is_empty()),
            true,
            "no CBW went out"
        );
    }

    /// A pipe whose max transfer is below one sector is refused with the device-error status
    /// before any command goes out — the run would otherwise chunk to zero and spin.
    #[test]
    fn a_pipe_that_cannot_move_a_sector_is_refused() {
        let mut lun = MscLun::new(FakePipe::new(64, 256), 3, interface());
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
        let lun = MscLun::adopted(
            FakePipe::new(64, 1024),
            3,
            interface(),
            u64::from(u32::MAX) + 10,
            false,
        );
        with_pipe(&lun, |pipe| pipe.sent.clear());
        let mut buffer = [0u8; 2 * SECTOR_SIZE];
        // LBA 0xFFFFFFFF with one sector ends exactly at 2^32: allowed, and the CDB goes out
        // with the full 32-bit LBA.
        assert_eq!(
            lun.read(u64::from(u32::MAX), &mut buffer[..SECTOR_SIZE]),
            Ok(())
        );
        let cbws = with_pipe(&lun, |pipe| {
            pipe.sent
                .iter()
                .filter(|p| p.len() == CBW_LEN)
                .cloned()
                .collect::<Vec<_>>()
        });
        assert_eq!(cbws.len(), 1);
        assert_eq!(&cbws[0][17..21], &u32::MAX.to_be_bytes());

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

    /// A stalled CBW fails the probe with the device-error status; a failed CSW sends REQUEST
    /// SENSE before returning the error; a corrupted CSW signature and a short data stage are
    /// refused.
    #[test]
    fn the_error_and_stall_paths() {
        // Stall on the first CBW.
        let mut lun = MscLun::new(FakePipe::new(64, 1024), 3, interface());
        with_pipe(&lun, |pipe| pipe.fault = Some(PipeError::Stalled));
        assert_eq!(lun.init(), Err(STATUS_IO_DEVICE_ERROR));
        assert_eq!(with_pipe(&lun, |pipe| pipe.sent.len()), 1);

        // Failed CSW: the REQUEST SENSE follows it.
        let mut lun = MscLun::new(FakePipe::new(64, 1024), 3, interface());
        with_pipe(&lun, |pipe| pipe.csw_status = Some(CSW_STATUS_FAILED));
        assert_eq!(lun.init(), Err(STATUS_IO_DEVICE_ERROR));
        let ops: Vec<u8> = with_pipe(&lun, |pipe| {
            pipe.sent
                .iter()
                .filter(|p| p.len() == CBW_LEN)
                .map(|p| p[15])
                .collect()
        });
        assert_eq!(ops, [OP_INQUIRY, OP_REQUEST_SENSE]);

        // A corrupted CSW signature is refused.
        let lun = lun_with_fake();
        with_pipe(&lun, |pipe| pipe.corrupt_csw = true);
        let mut buffer = [0u8; SECTOR_SIZE];
        assert_eq!(lun.read(0, &mut buffer), Err(STATUS_IO_DEVICE_ERROR));

        // A short data stage is refused.
        let lun = lun_with_fake();
        with_pipe(&lun, |pipe| pipe.short_data = true);
        assert_eq!(lun.read(0, &mut buffer), Err(STATUS_IO_DEVICE_ERROR));

        // A bulk-IN stall mid-command fails the read.
        let lun = lun_with_fake();
        with_pipe(&lun, |pipe| {
            pipe.fault = Some(PipeError::Stalled);
        });
        assert_eq!(lun.read(0, &mut buffer), Err(STATUS_IO_DEVICE_ERROR));
    }
}
