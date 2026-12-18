//! The simulated xHCI controller the host tests run the driver over, in three parts:
//!
//! - this file: the register file (capability, operational, runtime and doorbell windows at the
//!   offsets the capability registers name), the controller's reset and run model, and the
//!   [`Mmio`]/[`Delay`] implementations the driver runs against;
//! - [`ports`]: the root-hub ports' PORTSC;
//! - [`machine`]: the command ring, the endpoint rings and the event ring, answering commands
//!   (enable-slot, address-device, configure-endpoint, stop/reset-endpoint, set-dequeue) and
//!   running control transfers against queued device responses and bulk/interrupt transfers against
//!   queued bulk responses.
//!
//! The machine is synchronous, modeled on the documented controller behavior: a doorbell write
//! runs the ring it
//! rings, a reset write resets at once, a port reset completes inside the write. The driver's
//! waits therefore find their completions on the first poll; a transfer whose device has no
//! response queued NAKs forever, which is what the timeout and cancel tests exercise. Simulated
//! time advances only through the driver's waits ([`Delay`]), so a test asserts on how long a
//! sequence waited and nothing sleeps.
//!
//! The driver's common buffer is shared with the machine through a raw view ([`MemView`]): the
//! test leaks the buffer, hands the driver its slice and the sim the pointer, exactly as the
//! UHCI sim walks the schedule's arrays. The tests are single-threaded and the buffer outlives
//! the sim.

mod machine;
mod ports;

pub use machine::CommandLog;
use machine::Machine;
pub use ports::Ports;

use super::trb::Trb;
use super::Delay;
use super::{
    Geometry,
    Mmio,
    CAP_CAPLENGTH,
    CAP_DBOFF,
    CAP_HCCPARAMS1,
    CAP_HCSPARAMS1,
    CAP_HCSPARAMS2,
    CAP_RTSOFF,
    CMD_HCRST,
    CMD_RUN,
    CRCR_CA,
    CRCR_CRR,
    CRCR_CS,
    CRCR_RCS,
    OP_CONFIG,
    OP_CRCR,
    OP_DCBAAP,
    OP_PAGESIZE,
    OP_PORTSC,
    OP_USBCMD,
    OP_USBSTS,
    RUN_ERDP,
    RUN_ERSTBA,
    RUN_ERSTSZ,
    STS_ACK,
    STS_HCH,
};

/// The capability registers' length: the operational window starts here.
pub const CAP_LENGTH: u32 = 0x40;
/// The runtime window's offset.
pub const RTSOFF: u32 = 0x1000;
/// The doorbell window's offset.
pub const DBOFF: u32 = 0x2000;

/// The sim's configuration: what the capability registers report.
#[derive(Clone, Copy, Debug)]
pub struct SimConfig {
    /// Root-hub ports.
    pub ports: u8,
    /// Device slots.
    pub slots: u8,
    /// The context entry size in bytes (32 or 64).
    pub context_size: usize,
    /// The page size in bytes.
    pub page_size: u32,
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig {
            ports: 8,
            slots: 64,
            context_size: 32,
            page_size: 4096,
        }
    }
}

/// The driver's common buffer as the machine sees it: a raw view plus its bus base.
#[derive(Clone, Copy)]
pub struct MemView {
    ptr: *mut u8,
    bus: u64,
    len: usize,
}

// The view points at the test's own buffer, which outlives the sim; the tests are
// single-threaded, so the raw view may cross threads.
unsafe impl Send for MemView {}
unsafe impl Sync for MemView {}

impl MemView {
    /// The byte offset of the bus address `bus` within the buffer.
    fn offset(&self, bus: u64) -> usize {
        let offset = bus.wrapping_sub(self.bus) as usize;
        assert!(offset < self.len, "bus address {bus:#x} outside the buffer");
        offset
    }

    /// Read `out.len()` bytes from the bus address `bus`.
    pub fn read_bytes(&self, bus: u64, out: &mut [u8]) {
        let offset = self.offset(bus);
        // SAFETY: the buffer outlives the sim (the test leaks it) and the view covers exactly
        // its bytes; the source and `out` are disjoint (the machine reads into its own locals).
        unsafe { core::ptr::copy_nonoverlapping(self.ptr.add(offset), out.as_mut_ptr(), out.len()) }
    }

    /// Write `bytes` at the bus address `bus`.
    pub fn write_bytes(&self, bus: u64, bytes: &[u8]) {
        let offset = self.offset(bus);
        // SAFETY: as above; `bytes` is the caller's own slice, disjoint from the buffer.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), self.ptr.add(offset), bytes.len()) }
    }

    /// Read the u32 at the bus address `bus`, little-endian as the driver's own accessors read.
    pub fn read_u32(&self, bus: u64) -> u32 {
        let mut bytes = [0u8; 4];
        self.read_bytes(bus, &mut bytes);
        u32::from_le_bytes(bytes)
    }

    /// Write the u32 at the bus address `bus`.
    pub fn write_u32(&self, bus: u64, value: u32) {
        self.write_bytes(bus, &value.to_le_bytes());
    }

    /// Read the u64 at the bus address `bus`.
    pub fn read_u64(&self, bus: u64) -> u64 {
        u64::from(self.read_u32(bus)) | (u64::from(self.read_u32(bus + 4)) << 32)
    }

    /// Read the TRB at the bus address `bus`.
    pub fn read_trb(&self, bus: u64) -> Trb {
        Trb([
            self.read_u32(bus),
            self.read_u32(bus + 4),
            self.read_u32(bus + 8),
            self.read_u32(bus + 12),
        ])
    }

    /// Write the TRB at the bus address `bus`.
    pub fn write_trb(&self, bus: u64, trb: &Trb) {
        for (index, dword) in trb.0.iter().enumerate() {
            self.write_u32(bus + 4 * index as u64, *dword);
        }
    }

    /// Fill the whole buffer with `byte` (the firmware-DMA canary).
    pub fn fill(&self, byte: u8) {
        // SAFETY: the buffer outlives the sim (the test leaks it) and the view covers exactly
        // its bytes.
        unsafe { core::ptr::write_bytes(self.ptr, byte, self.len) }
    }
}

/// The simulated controller.
pub struct Sim {
    config: SimConfig,
    /// The flat register file: one dword per four bytes of the BAR.
    regs: Vec<u32>,
    /// Every register write, as (offset, value).
    pub writes: Vec<(u32, u32)>,
    now_us: u64,
    ports: Ports,
    machine: Machine,
    mem: Option<MemView>,
    /// Hold the reset bit set forever (a controller whose reset never completes).
    stuck_reset: bool,
    /// Model a firmware-running controller's in-flight DMA: landing in the common buffer the
    /// moment the driver halts it.
    firmware_dma: bool,
    /// Wedge the command ring: a rung command doorbell is ignored, so no command completes.
    stuck_command: bool,
}

// The sim holds a raw view of the test's buffer; single-threaded tests, buffer outlives the sim.
unsafe impl Send for Sim {}

impl Sim {
    /// A sim with the default configuration.
    pub fn new() -> Self {
        Self::with_config(SimConfig::default())
    }

    /// A sim reporting `config` in its capability registers.
    pub fn with_config(config: SimConfig) -> Self {
        let dwords = ((DBOFF + 4 * (u32::from(config.slots) + 1)) / 4) as usize;
        let mut sim = Sim {
            config,
            regs: vec![0; dwords],
            writes: Vec::new(),
            now_us: 0,
            ports: Ports::new(config.ports),
            machine: Machine::new(usize::from(config.slots), config.context_size),
            mem: None,
            stuck_reset: false,
            firmware_dma: false,
            stuck_command: false,
        };
        // The capability registers.
        sim.set_reg(CAP_CAPLENGTH, CAP_LENGTH | (0x0100 << 16));
        sim.set_reg(
            CAP_HCSPARAMS1,
            (u32::from(config.ports) << 24) | (1 << 8) | u32::from(config.slots),
        );
        sim.set_reg(CAP_HCSPARAMS2, 0);
        sim.set_reg(
            CAP_HCCPARAMS1,
            1 | if config.context_size == 64 { 1 << 2 } else { 0 },
        );
        sim.set_reg(CAP_DBOFF, DBOFF);
        sim.set_reg(CAP_RTSOFF, RTSOFF);
        // The operational registers as the reset leaves them: halted, 4 KiB pages.
        sim.set_reg(CAP_LENGTH + OP_USBSTS, STS_HCH);
        let page_bit = config.page_size.trailing_zeros().saturating_sub(12);
        sim.set_reg(CAP_LENGTH + OP_PAGESIZE, 1 << page_bit);
        sim
    }

    /// The geometry this sim reports.
    pub fn geometry(&mut self) -> Geometry {
        Geometry::read(self).expect("the sim's capability registers are sane")
    }

    /// Attach the driver's common buffer: the raw pointer, its bus base and its length. The
    /// buffer must outlive the sim.
    pub fn attach_memory(&mut self, ptr: *mut u8, bus: u64, len: usize) {
        self.mem = Some(MemView { ptr, bus, len });
    }

    /// The memory view, when attached.
    fn mem(&self) -> MemView {
        self.mem.expect("the sim's memory is attached")
    }

    /// Simulated time, in µs.
    pub fn now_us(&self) -> u64 {
        self.now_us
    }

    /// Whether the controller is running (the halt bit clear).
    pub fn running(&self) -> bool {
        self.reg(self.sts_at()) & STS_HCH == 0
    }

    /// Read a register of the flat file (tests).
    pub fn reg(&self, offset: u32) -> u32 {
        self.regs[(offset / 4) as usize]
    }

    /// Write a register of the flat file directly (tests).
    pub fn set_reg(&mut self, offset: u32, value: u32) {
        self.regs[(offset / 4) as usize] = value;
    }

    /// The USBSTS dword's index.
    fn sts_at(&self) -> u32 {
        CAP_LENGTH + OP_USBSTS
    }

    /// Plug a device at the speed id `speed` into `port` (1-based), reporting the connect
    /// change as an event when the event ring is up.
    pub fn plug(&mut self, port: u8, speed: u8) {
        self.ports.plug(port, speed);
        let mem = self.mem;
        if let Some(mem) = mem {
            self.machine.port_event(&mem, port);
        }
    }

    /// Unplug `port`'s device.
    pub fn unplug(&mut self, port: u8) {
        self.ports.unplug(port);
        let mem = self.mem;
        if let Some(mem) = mem {
            self.machine.port_event(&mem, port);
        }
    }

    /// PORTSC of `port` as read.
    pub fn portsc(&self, port: u8) -> u32 {
        self.ports.read(port)
    }

    /// Queue a device response for the next IN data stage.
    pub fn queue_response(&mut self, bytes: &[u8]) {
        self.machine.queue_response(bytes);
    }

    /// Queue a device response for the next bulk/interrupt IN transfer.
    pub fn queue_bulk_response(&mut self, bytes: &[u8]) {
        self.machine.queue_bulk_response(bytes);
    }

    /// Stall the next control transfer's setup stage (until cleared).
    pub fn set_stall(&mut self, stall: bool) {
        self.machine.set_stall(stall);
    }

    /// Stall the bulk/interrupt transfers (until cleared).
    pub fn set_bulk_stall(&mut self, stall: bool) {
        self.machine.set_bulk_stall(stall);
    }

    /// Hold the reset bit set forever, so a reset never completes.
    pub fn set_stuck_reset(&mut self, stuck: bool) {
        self.stuck_reset = stuck;
    }

    /// Model the firmware's in-flight DMA landing in the common buffer when the driver halts
    /// a running controller.
    pub fn set_firmware_dma(&mut self, on: bool) {
        self.firmware_dma = on;
    }

    /// Wedge the command ring: rung command doorbells are ignored, so no command completes.
    pub fn set_stuck_command(&mut self, stuck: bool) {
        self.stuck_command = stuck;
    }

    /// Refuse Set TR Dequeue commands while set.
    pub fn set_fail_set_dequeue(&mut self, fail: bool) {
        self.machine.set_fail_set_dequeue(fail);
    }

    /// The processed commands.
    pub fn command_log(&self) -> &[CommandLog] {
        &self.machine.log
    }

    /// The SETUP packets that went out on endpoint rings.
    pub fn setups(&self) -> &[[u8; 8]] {
        &self.machine.setups
    }

    /// The OUT data stages seen on endpoint rings.
    pub fn out_data(&self) -> &[u8] {
        &self.machine.out_data
    }

    /// The bulk/interrupt OUT data seen on the extra endpoints' rings.
    pub fn bulk_out(&self) -> &[u8] {
        &self.machine.bulk_out
    }

    /// The controller reset (the HCRST write): the operational registers to their defaults, the
    /// machine and ports reset.
    fn controller_reset(&mut self) {
        for index in 0..(RTSOFF / 4) as usize {
            self.regs[index] = 0;
        }
        // The capability registers are re-written below (they live below CAP_LENGTH and were
        // just cleared).
        self.set_reg(CAP_CAPLENGTH, CAP_LENGTH | (0x0100 << 16));
        self.set_reg(
            CAP_HCSPARAMS1,
            (u32::from(self.config.ports) << 24) | (1 << 8) | u32::from(self.config.slots),
        );
        self.set_reg(
            CAP_HCCPARAMS1,
            1 | if self.config.context_size == 64 {
                1 << 2
            } else {
                0
            },
        );
        self.set_reg(CAP_DBOFF, DBOFF);
        self.set_reg(CAP_RTSOFF, RTSOFF);
        self.set_reg(CAP_LENGTH + OP_USBSTS, STS_HCH);
        let page_bit = self.config.page_size.trailing_zeros().saturating_sub(12);
        self.set_reg(CAP_LENGTH + OP_PAGESIZE, 1 << page_bit);
        self.machine.reset();
        self.ports.controller_reset();
    }

    /// An operational register write.
    fn write_oper(&mut self, reg: u32, value: u32) {
        let at = CAP_LENGTH + reg;
        match reg {
            OP_USBCMD => {
                if value & CMD_HCRST != 0 {
                    if self.stuck_reset {
                        // The reset bit stays set: the reset never completes.
                        self.set_reg(at, value & 0xC0F);
                        return;
                    }
                    self.controller_reset();
                    return;
                }
                let running = self.reg(at) & CMD_RUN != 0;
                if value & CMD_RUN != 0 && !running {
                    let sts = self.sts_at();
                    self.set_reg(sts, self.reg(sts) & !STS_HCH);
                } else if value & CMD_RUN == 0 && running {
                    let sts = self.sts_at();
                    self.set_reg(sts, self.reg(sts) | STS_HCH);
                    if self.firmware_dma {
                        // The firmware's in-flight DMA lands the moment the controller stops.
                        if let Some(mem) = self.mem {
                            mem.fill(0xA5);
                        }
                    }
                }
                self.set_reg(at, value & 0xC0F);
                // CRR follows the run state while the ring is enabled (RCS).
                let crcr_at = CAP_LENGTH + OP_CRCR;
                let crcr = self.reg(crcr_at);
                if value & CMD_RUN != 0 && crcr & CRCR_RCS != 0 {
                    self.set_reg(crcr_at, crcr | CRCR_CRR);
                } else if value & CMD_RUN == 0 {
                    self.set_reg(crcr_at, crcr & !CRCR_CRR);
                }
            }
            OP_USBSTS => {
                self.set_reg(at, self.reg(at) & !(value & STS_ACK));
            }
            OP_CRCR => {
                let crr = self.reg(at) & CRCR_CRR;
                self.set_reg(at, (value & 0xFFFF_FFCF) | crr);
            }
            r if r == OP_CRCR + 4 => {
                self.set_reg(at, value);
                let low = self.reg(at - 4);
                if low & (CRCR_CA | CRCR_CS) != 0 {
                    // Command Abort/Stop: the ring stops once the xHC finishes the current
                    // TRB — immediately here, never while the ring is wedged (CRR stays set).
                    let mem = self.mem();
                    self.machine.command_ring_stopped(&mem);
                    if !self.stuck_command {
                        self.set_reg(at - 4, low & !CRCR_CRR);
                    }
                } else if low & CRCR_CRR == 0 {
                    // Ring programming while stopped: the new pointer takes effect, and a
                    // running controller with RCS set starts the ring (CRR).
                    let base = (u64::from(low) & !0x3F) | (u64::from(value) << 32);
                    self.machine.command_ring_init(base);
                    if self.running() && low & CRCR_RCS != 0 {
                        self.set_reg(at - 4, low | CRCR_CRR);
                    }
                }
                // CA and CS self-clear.
                self.set_reg(at - 4, self.reg(at - 4) & !(CRCR_CA | CRCR_CS));
            }
            OP_DCBAAP => {
                self.set_reg(at, value & 0xFFFF_FFC0);
            }
            r if r == OP_DCBAAP + 4 => {
                self.set_reg(at, value);
                let base = u64::from(self.reg(at - 4)) | (u64::from(value) << 32);
                self.machine.dcbaa_set(base);
            }
            OP_CONFIG => {
                self.set_reg(at, value & 0xFF);
            }
            r if (OP_PORTSC..OP_PORTSC + 0x10 * u32::from(self.config.ports)).contains(&r)
                && (r - OP_PORTSC) % 0x10 == 0 =>
            {
                let port = ((r - OP_PORTSC) / 0x10 + 1) as u8;
                let notify = self.ports.write(port, value);
                if notify != 0 {
                    let mem = self.mem();
                    self.machine.port_event(&mem, port);
                }
            }
            _ => {
                self.set_reg(at, value);
            }
        }
    }

    /// A runtime register write.
    fn write_run(&mut self, reg: u32, value: u32) {
        let at = RTSOFF + reg;
        match reg {
            RUN_ERSTSZ => self.set_reg(at, value & 0xFFFF),
            RUN_ERSTBA => self.set_reg(at, value & 0xFFFF_FFC0),
            r if r == RUN_ERSTBA + 4 => {
                self.set_reg(at, value);
                let erst = u64::from(self.reg(at - 4)) | (u64::from(value) << 32);
                let mem = self.mem();
                self.machine.event_ring_init(&mem, erst);
            }
            RUN_ERDP => {
                self.set_reg(at, value & !0x8);
                let erdp = u64::from(self.reg(at)) | (u64::from(self.reg(at + 4)) << 32);
                self.machine.event_dp_set(erdp);
            }
            r if r == RUN_ERDP + 4 => {
                self.set_reg(at, value);
                let erdp = u64::from(self.reg(at - 4)) | (u64::from(value) << 32);
                self.machine.event_dp_set(erdp);
            }
            _ => self.set_reg(at, value),
        }
    }

    /// A doorbell write.
    fn write_doorbell(&mut self, index: u32, value: u32) {
        if !self.running() {
            return; // doorbells are ignored while halted
        }
        let mem = self.mem();
        if index == 0 {
            if value == 0 && !self.stuck_command {
                self.machine.process_commands(&mem, &self.ports);
            }
            return;
        }
        let epid = (value & 0xFF) as u8;
        if index as usize <= usize::from(self.config.slots) && (1..=31).contains(&epid) {
            self.machine.kick_endpoint(&mem, index as u8, epid);
        }
    }
}

impl Mmio for Sim {
    fn read32(&mut self, offset: u32) -> u32 {
        assert!(offset % 4 == 0, "unaligned register read at {offset:#x}");
        if offset < CAP_LENGTH {
            return self.reg(offset);
        }
        if offset < RTSOFF {
            let reg = offset - CAP_LENGTH;
            if (OP_PORTSC..OP_PORTSC + 0x10 * u32::from(self.config.ports)).contains(&reg)
                && (reg - OP_PORTSC) % 0x10 == 0
            {
                let port = ((reg - OP_PORTSC) / 0x10 + 1) as u8;
                return self.ports.read(port);
            }
            if reg == OP_CRCR {
                // CRR (bit 3) is read-only status and stays visible; CS and CA (bits 1-2)
                // self-clear, so reads mask them.
                return self.reg(offset) & !0x6;
            }
            return self.reg(offset);
        }
        if offset < DBOFF {
            return self.reg(offset);
        }
        0
    }

    fn write32(&mut self, offset: u32, value: u32) {
        assert!(offset % 4 == 0, "unaligned register write at {offset:#x}");
        self.writes.push((offset, value));
        if offset < CAP_LENGTH {
            return; // the capability registers are read-only
        }
        if offset < RTSOFF {
            self.write_oper(offset - CAP_LENGTH, value);
            return;
        }
        if offset < DBOFF {
            self.write_run(offset - RTSOFF, value);
            return;
        }
        self.write_doorbell((offset - DBOFF) / 4, value);
    }
}

impl Delay for Sim {
    fn delay_us(&mut self, microseconds: u32) {
        self.now_us += u64::from(microseconds);
    }
}

#[cfg(test)]
mod tests {
    use super::super::trb::{enable_slot, TYPE_COMMAND_COMPLETION};
    use super::super::{CMD_RUN, OP_USBCMD};
    use super::*;

    /// The capability registers report the configuration, and the geometry decodes them.
    #[test]
    fn the_capability_registers_report_the_configuration() {
        let mut sim = Sim::new();
        let geom = sim.geometry();
        assert_eq!(geom.ports, 8);
        assert_eq!(geom.slots, 64);
        assert_eq!(geom.context_size, 32);
        assert_eq!(geom.page_size, 4096);
        assert_eq!(geom.cap_length, CAP_LENGTH);
        assert_eq!(geom.dboff, DBOFF);
        assert_eq!(geom.rtsoff, RTSOFF);
        assert!(!sim.running(), "halted out of the reset");

        let mut sim = Sim::with_config(SimConfig {
            ports: 2,
            slots: 4,
            context_size: 64,
            page_size: 4096,
        });
        let geom = sim.geometry();
        assert_eq!(geom.ports, 2);
        assert_eq!(geom.slots, 4);
        assert_eq!(geom.context_size, 64);
    }

    /// The run bit clears the halt bit, the reset write resets everything synchronously.
    #[test]
    fn the_run_and_reset_model() {
        let mut sim = Sim::new();
        sim.write32(CAP_LENGTH + OP_USBCMD, CMD_RUN);
        assert!(sim.running());
        sim.write32(CAP_LENGTH + OP_USBCMD, CMD_HCRST);
        assert!(!sim.running(), "the reset halts");
        assert_eq!(
            sim.reg(CAP_LENGTH + OP_USBCMD),
            0,
            "the command register cleared"
        );
        assert_eq!(
            sim.reg(CAP_LENGTH + OP_CRCR),
            0,
            "the command ring pointer cleared"
        );
        // The capability registers survive the reset.
        assert_eq!(sim.geometry().ports, 8);
    }

    /// A doorbell write while halted is ignored; running, it processes the command ring.
    #[test]
    fn doorbells_need_a_running_controller() {
        let mut sim = Sim::new();
        let bus = 0x0050_0000u64;
        let mut buf = vec![0u8; 4096].into_boxed_slice();
        sim.attach_memory(buf.as_mut_ptr(), bus, buf.len());
        // Program the command ring at bus+0x100 and the event ring at bus+0x200 (ERST at
        // bus+0x300), the way the driver's bring-up does.
        sim.write32(CAP_LENGTH + OP_CRCR, (bus + 0x100) as u32 | 1);
        sim.write32(CAP_LENGTH + OP_CRCR + 4, 0);
        sim.set_reg(RTSOFF + RUN_ERSTSZ, 1);
        {
            let mem = sim.mem();
            mem.write_u32(bus + 0x300, (bus + 0x200) as u32);
            mem.write_u32(bus + 0x304, 0);
            mem.write_u32(bus + 0x308, 16);
            mem.write_u32(bus + 0x30C, 0);
        }
        sim.write32(RTSOFF + RUN_ERSTBA, (bus + 0x300) as u32);
        sim.write32(RTSOFF + RUN_ERSTBA + 4, 0);

        // Halted: the doorbell does nothing.
        {
            let mem = sim.mem();
            mem.write_trb(bus + 0x100, &enable_slot().with_cycle(true));
        }
        sim.write32(DBOFF, 0);
        assert!(sim.command_log().is_empty(), "halted: no command ran");

        // Running: the command completes into the event ring.
        sim.write32(CAP_LENGTH + OP_USBCMD, CMD_RUN);
        sim.write32(DBOFF, 0);
        assert_eq!(sim.command_log().len(), 1);
        let mem = sim.mem();
        let event = mem.read_trb(bus + 0x200);
        assert!(event.cycle());
        assert_eq!(event.trb_type(), TYPE_COMMAND_COMPLETION);
        assert_eq!(event.completion_code(), 1);
        assert_eq!(event.slot_id(), 1);
        assert_eq!(event.parameter(), bus + 0x100);
    }
}
