//! The UHCI (Universal Host Controller Interface) driver: one PCI function's bring-up from
//! "found by the scan" to "empty schedule running with the root hub's ports powered", with every
//! step reported on COM1, and the [`HostController`] implementation the hub, mass-storage and HID
//! slices drive.
//!
//! A UHCI function reports PCI class 0x0C0300 (base 0x0C serial bus, subclass 0x03 USB, prog IF
//! 0x00); the probe also claims 0x0C0310. Its register block is the I/O BAR (BAR4, base = BAR &
//! 0xFFFC), 32 bytes of 16-bit registers:
//!
//! - `0x00` USBCMD — bit 0 Run/Stop, bit 1 HCRESET, bit 2 GRESET, bit 3 EGSM, bit 4 FGR, bit 5
//!   SWDBG, bit 6 Configure Flag, bit 7 MAXP (1 = 64-byte, 0 = 32-byte reclamation packets);
//! - `0x02` USBSTS — bit 0 USBINT, bit 1 USB error interrupt, bit 2 Resume Detect, bit 3 Host
//!   System Error, bit 4 Host Controller Process Error, bit 5 HCHalted (read-only); the others
//!   write-1-to-clear;
//! - `0x04` USBINTR — the interrupt enables: bit 0 Timeout/CRC, bit 1 Resume, bit 2 Interrupt On
//!   Complete, bit 3 Short Packet;
//! - `0x06` FRNUM — the 11-bit frame number (bits 0-10), advancing about once per millisecond;
//! - `0x08` FRBASEADD (here [`FRLISTBASE`]) — the 32-bit physical base of the frame list: 1024
//!   32-bit entries (4 KiB, 4 KiB aligned: bits 11:0 are not writable);
//! - `0x0C` SOFMOD, `0x10..` PORTSC1..N — one 16-bit port status/control per root-hub port, in
//!   UHCI's own bit layout ([`port`]), translated into the seam's neutral port status.
//!
//! A frame list entry's low bits are its flags: bit 0 set means terminate (the entry points at
//! nothing), bit 1 set means the entry points at a queue head, both clear means a TD. The
//! schedule's skeleton ([`qh`]) points every entry at the control queue head, chained to the bulk
//! queue head, so both queues are serviced in every frame; a transfer's TD chain hangs off its
//! queue head's element pointer.
//!
//! The register machine is generic over [`Io`], so the host tests run it against a simulated
//! register file and the target against real port I/O. The bring-up sequence ([`bring_up`]) is
//! pure over the register block, the frame list's bus address and memory, and a step reporter;
//! the target's probe ([`target::init`]) supplies the real ports, a common buffer from
//! [`crate::mem::dma`] for the frame list and the schedule's TD/data area, and the node's
//! routed interrupt (the pin's ISA line, its vector and its level through
//! [`crate::dev::routing`]) for the controller's frame-list interrupt.
//!
//! Transfers: [`td`] is the 16-byte transfer descriptor and its bit layout, [`transfer`] builds
//! the TD chain — control (SETUP/DATA/STATUS) or bulk (the data split into chunks) — in the
//! common buffer, [`qh`] hangs it off its queue head and reads its completion off the queue, and
//! the [`HostController`] implementation's submit/poll_completion run that seam, tracking each
//! device's bulk endpoints' data toggles ([`toggle`]). [`sim`] is the simulated register file the
//! host tests run the whole machine over, schedule walking included.

// The register map's full bit set, the transfer seam's helpers and the target probe serve the
// later slices (interrupt transfers, mass storage, HID); the target build sees no caller for
// all of it yet.
#![cfg_attr(not(test), allow(dead_code))]

pub mod delay;
pub mod handoff;
pub mod port;
pub mod qh;
pub mod reset;
pub mod slots;
pub mod td;
pub mod toggle;
pub mod transfer;

use td::Td;

use crate::hal::Io;
use crate::hw::usb::Step;
// The test harness drives the seam and the transfer types through `use super::*`.
#[cfg(test)]
use crate::hw::usb::{HostController, InterruptEvent};

// --- The register block (the I/O BAR4 base plus these offsets) --------------------------------

/// USBCMD, the command register.
pub const USBCMD: u16 = 0x00;
/// USBSTS, the status register (write-1-to-clear).
pub const USBSTS: u16 = 0x02;
/// USBINTR, the interrupt enable register.
pub const USBINTR: u16 = 0x04;
/// FRNUM, the frame number register.
pub const FRNUM: u16 = 0x06;
/// FRBASEADD, the frame list's 32-bit physical base (4 KiB aligned).
pub const FRLISTBASE: u16 = 0x08;
/// SOFMOD, the SOF timing adjust register.
pub const SOFMOD: u16 = 0x0C;
/// PORTSC1: one 16-bit port status/control per port from here.
pub const PORTSC: u16 = 0x10;

/// How many root-hub ports the UHCI function carries: the register block's PORTSC1/PORTSC2 at
/// `0x10`/`0x12` (the UHCI register map has no port-count register).
pub const ROOT_HUB_PORTS: u8 = 2;

/// The PORTSC register of root-hub port `port` (1-based): one 16-bit register per port from
/// [`PORTSC`].
pub const fn portsc(port: u8) -> u16 {
    PORTSC + 2 * (port as u16 - 1)
}

/// USBCMD bit 0: Run/Stop (0 = halted).
pub const CMD_RUN: u16 = 1 << 0;
/// USBCMD bit 1: HCRESET, the host controller reset (write 1; the controller clears it when
/// done).
pub const CMD_HCRESET: u16 = 1 << 1;
/// USBCMD bit 2: GRESET, the global reset (software holds it at least 10 ms and clears it; not
/// self-clearing).
pub const CMD_GRESET: u16 = 1 << 2;
/// USBCMD bit 3: EGSM, enter global suspend mode.
pub const CMD_EGSM: u16 = 1 << 3;
/// USBCMD bit 4: FGR, force global resume.
pub const CMD_FGR: u16 = 1 << 4;
/// USBCMD bit 5: SWDBG, software debug (single-step) mode.
pub const CMD_SWDBG: u16 = 1 << 5;
/// USBCMD bit 6: Configure Flag (software's own: set once configuration is done).
pub const CMD_CONFIGURE: u16 = 1 << 6;
/// USBCMD bit 7: MAXP, the full-speed bandwidth reclamation packet size (1 = 64 bytes, 0 = 32).
pub const CMD_MAXP: u16 = 1 << 7;

/// USBSTS bit 0: an interrupt occurred.
pub const STS_USBINT: u16 = 1 << 0;
/// USBSTS bit 1: a USB error interrupt.
pub const STS_USBERR: u16 = 1 << 1;
/// USBSTS bit 2: resume detect.
pub const STS_RESUME: u16 = 1 << 2;
/// USBSTS bit 3: Host System Error (a PCI error on the controller's own access; it halts).
pub const STS_HOST_SYSTEM_ERROR: u16 = 1 << 3;
/// USBSTS bit 4: Host Controller Process Error (the schedule failed a consistency check; it
/// halts).
pub const STS_PROCESS_ERROR: u16 = 1 << 4;
/// USBSTS bit 5: HCHalted (read-only: set while the controller is stopped).
pub const STS_HCHALTED: u16 = 1 << 5;
/// Every USBSTS bit: writing them all clears every latched bit (HCHalted, read-only, stays).
pub const STS_ALL: u16 = 0x003F;

/// USBINTR bit 0: timeout/CRC interrupt.
pub const INTR_TIMEOUT_CRC: u16 = 1 << 0;
/// USBINTR bit 1: resume interrupt.
pub const INTR_RESUME: u16 = 1 << 1;
/// USBINTR bit 2: interrupt on complete.
pub const INTR_IOC: u16 = 1 << 2;
/// USBINTR bit 3: short packet interrupt.
pub const INTR_SHORT_PACKET: u16 = 1 << 3;
/// Every USBINTR enable: the skeleton enables all four sources.
pub const INTR_ALL: u16 = 0x000F;

/// FRNUM's frame number field (bits 0-10).
pub const FRAME_NUMBER_MASK: u16 = 0x07FF;

// --- The frame list ----------------------------------------------------------------------------

/// The frame list's entries: 1024.
pub const FRAME_LIST_ENTRIES: usize = 1024;
/// The frame list's size in bytes: 4 KiB, so a page-aligned common buffer holds it.
pub const FRAME_LIST_BYTES: usize = FRAME_LIST_ENTRIES * 4;

/// The schedule's 16-byte slots in the common buffer: the queue heads ([`qh::QH_SLOTS`]), then the
/// chain area — enough for one outstanding transfer's chain (a control SETUP/DATA/STATUS, or a
/// bulk transfer of [`DATA_BYTES`]) with room to spare.
pub const TD_SLOTS: usize = qh::QH_SLOTS + 8;
/// The TD area's size in bytes, right after the frame list in the common buffer (the frame
/// list's 4 KiB keeps the queue heads and TDs 16-byte aligned).
pub const TD_AREA_BYTES: usize = TD_SLOTS * td::TD_BYTES;
/// The packet staging buffer's size in bytes (SETUP packet plus the control DATA stage), after
/// the TD area in the common buffer.
pub const DATA_BYTES: usize = 1024;

/// A frame list entry with its terminate bit (bit 0) set: a terminate marker pointing at
/// nothing. The skeleton's empty schedule is every entry this value.
pub const ENTRY_TERMINATE: u32 = td::LINK_TERMINATE;

/// Fill `entries` with the terminate marker: the empty schedule every frame points at.
pub fn fill_frame_list(entries: &mut [u32]) {
    entries.fill(ENTRY_TERMINATE);
}

// --- The PCI claim -----------------------------------------------------------------------------

/// The UHCI class code: base 0x0C, subclass 0x03, prog IF 0x00.
pub const CLASS_UHCI: u32 = 0x0C_03_00;
/// The OHCI class code: base 0x0C, subclass 0x03, prog IF 0x10.
pub const CLASS_OHCI: u32 = 0x0C_03_10;

/// Whether a node's 24-bit class code is one this driver probes (UHCI 0x0C0300, and 0x0C0310).
pub fn is_host_controller(class_code: u32) -> bool {
    class_code == CLASS_UHCI || class_code == CLASS_OHCI
}

// --- The register machine ----------------------------------------------------------------------

/// One UHCI function's register block, at the I/O base its BAR4 decodes to, with the schedule
/// it runs: the frame list (the common buffer at bus address `frame_list_bus`, its memory
/// `frame_list`), the TD array (at `tds_bus`, memory `tds`) and the packet staging buffer (at
/// `data_bus`, memory `data`), plus the one outstanding transfer, if any. The TD array's first
/// slots are the queue heads ([`qh`]).
pub struct Uhci<'a, IO> {
    io: IO,
    base: u16,
    frame_list_bus: u32,
    frame_list: Option<&'a mut [u32]>,
    tds_bus: u32,
    tds: Option<&'a mut [Td]>,
    data_bus: u32,
    data: Option<&'a mut [u8]>,
    pending: Option<transfer::Pending>,
    /// The frame number a transfer whose queue stopped early was unlinked in: its TD slots and
    /// staging buffer are reused only once the frame number moved past it.
    unlinked_at: Option<u16>,
    /// Each device's bulk endpoints' data toggles, per (address, endpoint, direction).
    /// Control transfers manage their own stage toggles; bulk ones advance here per packet.
    toggles: toggle::Toggles,
    /// The health check logged a fault already ([`Uhci::check_health`]).
    fault_logged: bool,
}

impl<'a, IO: Io> Uhci<'a, IO> {
    /// The register block at I/O `base`, running no schedule yet (the register machine's
    /// tests, and the interrupt entry, need none).
    pub const fn new(io: IO, base: u16) -> Self {
        Uhci {
            io,
            base,
            frame_list_bus: 0,
            frame_list: None,
            tds_bus: 0,
            tds: None,
            data_bus: 0,
            data: None,
            pending: None,
            unlinked_at: None,
            toggles: toggle::Toggles::new(),
            fault_logged: false,
        }
    }

    /// The register block at I/O `base`, running the frame list at bus address `bus` whose
    /// memory is `entries`.
    pub fn with_frame_list(io: IO, base: u16, bus: u32, entries: &'a mut [u32]) -> Self {
        Uhci {
            io,
            base,
            frame_list_bus: bus,
            frame_list: Some(entries),
            tds_bus: 0,
            tds: None,
            data_bus: 0,
            data: None,
            pending: None,
            unlinked_at: None,
            toggles: toggle::Toggles::new(),
            fault_logged: false,
        }
    }

    /// The register block at I/O `base`, running the full schedule out of one common buffer:
    /// the frame list at bus address `frame_list_bus` (memory `entries`), the TD array at
    /// `tds_bus` (memory `tds`), the packet staging buffer at `data_bus` (memory `data`). The
    /// schedule's skeleton is laid at once ([`qh::build_skeleton`]); bring-up lays it again.
    pub fn with_schedule(
        io: IO,
        base: u16,
        frame_list_bus: u32,
        entries: &'a mut [u32],
        tds_bus: u32,
        tds: &'a mut [Td],
        data_bus: u32,
        data: &'a mut [u8],
    ) -> Self {
        qh::build_skeleton(entries, Some(&mut *tds), tds_bus);
        Uhci {
            io,
            base,
            frame_list_bus,
            frame_list: Some(entries),
            tds_bus,
            tds: Some(tds),
            data_bus,
            data: Some(data),
            pending: None,
            unlinked_at: None,
            toggles: toggle::Toggles::new(),
            fault_logged: false,
        }
    }

    /// Read the 16-bit register at `offset` from the base.
    pub fn read(&mut self, offset: u16) -> u16 {
        self.io.read_word(self.base + offset)
    }

    /// Write the 16-bit register at `offset` from the base.
    pub fn write(&mut self, offset: u16, value: u16) {
        self.io.out_word(self.base + offset, value)
    }

    /// Read the 32-bit register at `offset` from the base.
    pub fn read32(&mut self, offset: u16) -> u32 {
        self.io.read_dword(self.base + offset)
    }

    /// Write the 32-bit register at `offset` from the base.
    pub fn write32(&mut self, offset: u16, value: u32) {
        self.io.out_dword(self.base + offset, value)
    }

    /// The register access itself (the tests run the simulated controller's frame between
    /// submit and poll through it).
    pub fn io_mut(&mut self) -> &mut IO {
        &mut self.io
    }

    /// Read one root-hub port's status/control register.
    pub fn read_portsc(&mut self, port: u8) -> u16 {
        self.read(portsc(port))
    }

    /// Write one root-hub port's status/control register.
    pub fn write_portsc(&mut self, port: u8, value: u16) {
        self.write(portsc(port), value)
    }

    /// USBCMD.
    pub fn command(&mut self) -> u16 {
        self.read(USBCMD)
    }

    /// USBSTS.
    pub fn status(&mut self) -> u16 {
        self.read(USBSTS)
    }

    /// FRNUM's frame number (bits 0-10).
    pub fn frame_number(&mut self) -> u16 {
        self.read(FRNUM) & FRAME_NUMBER_MASK
    }

    /// Clear every latched status bit (USBSTS is write-1-to-clear).
    pub fn clear_status(&mut self) {
        self.write(USBSTS, STS_ALL);
    }

    /// Point the frame list at `bus`, the common buffer's physical address.
    pub fn set_frame_list_base(&mut self, bus: u32) {
        self.write32(FRLISTBASE, bus);
    }

    /// Zero the frame counter.
    pub fn reset_frame_number(&mut self) {
        self.write(FRNUM, 0);
    }

    /// Enable the interrupt sources in `mask` (USBINTR).
    pub fn enable_interrupts(&mut self, mask: u16) {
        self.write(USBINTR, mask);
    }
}

// --- The bring-up ------------------------------------------------------------------------------

/// What bring-up read and set, for the report and the tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BringUp {
    /// USBCMD as the probe read it.
    pub command: u16,
    /// USBSTS as the probe read it.
    pub status: u16,
    /// The frame number the running controller reports.
    pub frame_number: u16,
    /// The frame list's bus address FRLISTBASE was pointed at.
    pub frame_list_bus: u32,
}

/// Probe one UHCI function and bring it up to an empty schedule running: read the capability
/// registers, reset the controller ([`Uhci::reset_controller`]: halt, the global reset held 10 ms,
/// then the host controller reset), build the frame list in `entries` (the common buffer at bus
/// address `frame_list_bus`) over the schedule's skeleton ([`qh::build_skeleton`], every entry
/// terminating when there is no TD array), point FRLISTBASE at it,
/// enable the frame-list interrupt sources, and start the controller. Each step is reported
/// through `report`. None when the host controller reset never completes.
pub fn bring_up<IO: Io + delay::Delay>(
    uhci: &mut Uhci<IO>,
    frame_list_bus: u32,
    entries: &mut [u32],
    report: &mut dyn FnMut(Step),
) -> Option<BringUp> {
    let command = uhci.command();
    let status = uhci.status();
    report(Step::Capabilities { command, status });

    if !uhci.reset_controller(report) {
        return None;
    }
    uhci.clear_status();

    let tds_bus = uhci.tds_bus;
    qh::build_skeleton(entries, uhci.tds.as_deref_mut(), tds_bus);
    uhci.pending = None;
    uhci.unlinked_at = None;
    uhci.set_frame_list_base(frame_list_bus);
    uhci.reset_frame_number();
    report(Step::FrameList {
        bus: frame_list_bus,
        entries: entries.len(),
    });

    uhci.enable_interrupts(INTR_ALL);
    report(Step::Interrupts { mask: INTR_ALL });

    uhci.run();
    let frame_number = uhci.frame_number();
    report(Step::Running { frame_number });

    Some(BringUp {
        command,
        status,
        frame_number,
        frame_list_bus,
    })
}

mod controller;

// --- On target: the real ports, the common buffer, the routed pin ------------------------------

#[cfg(target_arch = "x86")]
mod target;
#[cfg(target_arch = "x86")]
pub use target::init;

#[cfg(test)]
pub(crate) mod sim;

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::port::{PORTSC_CCS, PORTSC_CSC};
    use super::sim::Sim;
    use super::*;

    /// The probe claims exactly the two class codes the work order names — not EHCI (0x20) or
    /// xHCI (0x30, the controller the test harness's usb storage variant attaches).
    #[test]
    fn the_probe_claims_uhci_and_ohci_class_codes_only() {
        assert!(is_host_controller(CLASS_UHCI));
        assert_eq!(CLASS_UHCI, 0x0C_03_00);
        assert!(is_host_controller(CLASS_OHCI));
        assert_eq!(CLASS_OHCI, 0x0C_03_10);
        assert!(!is_host_controller(0x0C03_20), "EHCI is a later slice");
        assert!(!is_host_controller(0x0C03_30), "xHCI is a later slice");
        assert!(!is_host_controller(0x0C00_00));
        assert!(!is_host_controller(0x0300_00));
    }

    /// The frame list is 1024 entries (4 KiB), every one the terminate marker with bit 1 set.
    #[test]
    fn the_frame_list_is_1024_terminate_entries() {
        assert_eq!(FRAME_LIST_ENTRIES, 1024);
        assert_eq!(FRAME_LIST_BYTES, 4096);
        assert_ne!(ENTRY_TERMINATE & 0x1, 0, "bit 0 is the terminate bit");
        let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        fill_frame_list(&mut entries);
        assert!(entries.iter().all(|&entry| entry == ENTRY_TERMINATE));
    }

    /// Bring-up reads the capability registers, halts (waiting for HCHalted), holds the global
    /// reset 10 ms and clears it, then the host controller reset, builds the frame list, enables
    /// the interrupts, and starts the controller — each step reported in order, and the
    /// registers left configured.
    #[test]
    fn bring_up_resets_builds_the_frame_list_and_runs() {
        let mut sim = Sim::new(0xC000);
        // The firmware left the controller running with a latched interrupt and its own SOF
        // timing; it takes 700 µs to halt.
        sim.regs[USBCMD as usize / 2] = CMD_RUN | CMD_CONFIGURE;
        sim.regs[USBSTS as usize / 2] = STS_USBINT;
        sim.regs[FRNUM as usize / 2] = 0x0123;
        sim.regs[SOFMOD as usize / 2] = 0x22;
        sim.halt_delay_us = 700;

        let mut uhci = Uhci::new(&mut sim, 0xC000);
        let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut steps = Vec::new();
        let up = bring_up(&mut uhci, 0x0050_0000, &mut entries, &mut |step| {
            steps.push(step)
        })
        .expect("the simulated reset completes");

        assert_eq!(
            steps,
            [
                Step::Capabilities {
                    command: CMD_RUN | CMD_CONFIGURE,
                    status: STS_USBINT
                },
                Step::Halted,
                Step::GlobalReset,
                Step::HostReset { completed: true },
                Step::FrameList {
                    bus: 0x0050_0000,
                    entries: FRAME_LIST_ENTRIES
                },
                Step::Interrupts { mask: INTR_ALL },
                Step::Running { frame_number: 0 },
            ]
        );
        assert_eq!(
            up,
            BringUp {
                command: CMD_RUN | CMD_CONFIGURE,
                status: STS_USBINT,
                frame_number: 0,
                frame_list_bus: 0x0050_0000,
            }
        );

        // The frame list was filled and FRLISTBASE pointed at its bus address (a dword write).
        assert!(entries.iter().all(|&entry| entry == ENTRY_TERMINATE));
        assert_eq!(sim.read_dword(0xC000 + FRLISTBASE), 0x0050_0000);
        // The frame counter was zeroed, the interrupts enabled, SOFMOD left at its default, and
        // the controller started configured with 64-byte reclamation packets.
        assert_eq!(sim.regs[FRNUM as usize / 2], 0);
        assert_eq!(sim.regs[USBINTR as usize / 2], INTR_ALL);
        assert_eq!(sim.regs[SOFMOD as usize / 2], 0x40);
        assert_eq!(
            sim.regs[USBCMD as usize / 2],
            CMD_RUN | CMD_CONFIGURE | CMD_MAXP
        );
        assert_eq!(
            sim.regs[USBSTS as usize / 2],
            0,
            "status cleared (the W1C write of every bit went out), running"
        );
        // The global reset waited for the halt and was held its 10 ms.
        let (start, hold) = sim.greset_holds[0];
        assert!(start >= 700, "GRESET before the controller halted");
        assert!(hold >= u64::from(reset::GRESET_HOLD_US));

        // The global reset went out before the host controller reset, and the run bit only
        // after both.
        let writes = &sim.writes;
        assert!(writes.contains(&(USBSTS, STS_ALL)));
        let global = writes
            .iter()
            .position(|&(offset, value)| offset == USBCMD && value & CMD_GRESET != 0)
            .unwrap();
        let host = writes
            .iter()
            .position(|&(offset, value)| offset == USBCMD && value == CMD_HCRESET)
            .unwrap();
        let run = writes
            .iter()
            .position(|&(offset, value)| offset == USBCMD && value & CMD_RUN != 0)
            .unwrap();
        assert_eq!(
            writes[global + 1],
            (USBCMD, 0),
            "GRESET cleared by software"
        );
        assert!(
            global < host && host < run,
            "greset, then hcreset, then run"
        );
    }

    /// A controller whose reset bit never clears fails bring-up after the host-reset step, and
    /// leaves the frame list unbuilt.
    #[test]
    fn a_stuck_host_reset_fails_the_bring_up() {
        let mut sim = Sim::new(0xC000);
        sim.stuck_reset = true;
        let mut uhci = Uhci::new(&mut sim, 0xC000);
        let mut entries = [0xAAAA_AAAA; FRAME_LIST_ENTRIES];
        let mut steps = Vec::new();
        let up = bring_up(&mut uhci, 0x0050_0000, &mut entries, &mut |step| {
            steps.push(step)
        });
        assert_eq!(up, None);
        assert_eq!(
            steps,
            [
                Step::Capabilities {
                    command: 0,
                    status: 0
                },
                Step::Halted,
                Step::GlobalReset,
                Step::HostReset { completed: false },
            ],
            "the sequence stops at the stuck reset"
        );
        assert!(
            entries.iter().all(|&entry| entry == 0xAAAA_AAAA),
            "the frame list was not built"
        );
        assert_eq!(
            sim.read_dword(0xC000 + FRLISTBASE),
            0,
            "FRLISTBASE untouched"
        );
    }

    /// The register machine's word and dword accesses land at the base plus the offset. (The
    /// status register is write-1-to-clear, so the round trip uses SOFMOD as the scratch
    /// register.)
    #[test]
    fn the_register_accesses_address_the_base_plus_offset() {
        let mut sim = Sim::new(0xC080);
        let frame_number = {
            let mut uhci = Uhci::new(&mut sim, 0xC080);
            uhci.write(SOFMOD, 0xAAAA);
            assert_eq!(uhci.read(SOFMOD), 0xAAAA);
            uhci.write32(FRLISTBASE, 0xDEAD_BEEF);
            assert_eq!(uhci.read32(FRLISTBASE), 0xDEAD_B000, "4 KiB aligned");
            uhci.write(FRNUM, 0xFFFF);
            uhci.frame_number()
        };
        assert_eq!(sim.regs[SOFMOD as usize / 2], 0xAAAA);
        assert_eq!(sim.regs[FRLISTBASE as usize / 2], 0xB000);
        assert_eq!(sim.regs[FRLISTBASE as usize / 2 + 1], 0xDEAD);
        assert_eq!(frame_number, 0x07FF, "only FRNUM bits 0-10 count");
    }

    /// The trait's bring-up runs the sequence over the frame list the controller was built
    /// with; a controller built without one refuses.
    #[test]
    fn the_trait_bring_up_runs_the_sequence_over_its_frame_list() {
        let mut sim = Sim::new(0xC000);
        let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut steps = Vec::new();
        {
            let mut uhci = Uhci::with_frame_list(&mut sim, 0xC000, 0x0050_0000, &mut entries);
            assert!(HostController::bring_up(&mut uhci, &mut |step| {
                steps.push(step)
            }));
            assert_eq!(steps.len(), 7);
            assert_eq!(steps[6], Step::Running { frame_number: 0 });
        }
        assert!(entries.iter().all(|&entry| entry == ENTRY_TERMINATE));
        assert_eq!(sim.read_dword(0xC000 + FRLISTBASE), 0x0050_0000);

        let mut bare = Uhci::new(&mut sim, 0xC000);
        assert!(!HostController::bring_up(&mut bare, &mut |_| {}));
    }

    /// The interrupt entry acknowledges the latched status (the frame-list interrupt) and
    /// each root-hub port's change bits (the status-change path), and reports both.
    #[test]
    fn the_interrupt_entry_acks_the_status_and_the_port_changes() {
        let mut sim = Sim::new(0xC000);
        sim.regs[USBSTS as usize / 2] = STS_USBINT;
        sim.set_portsc(1, PORTSC_CCS | PORTSC_CSC);
        sim.set_portsc(2, 0);
        let (event, change_cleared, status_after) = {
            let mut uhci = Uhci::new(&mut sim, 0xC000);
            let event = HostController::handle_interrupt(&mut uhci);
            (event, uhci.port_status(1).connect_change(), uhci.status())
        };
        assert_eq!(
            event,
            InterruptEvent {
                status: u32::from(STS_USBINT),
                changed_ports: 0b01,
            }
        );
        // The status went out as a write-1-to-clear of every bit, and port 1's change bit was
        // acknowledged (written as 1, the read-only bits as 0); port 2 was left alone.
        assert!(sim.writes.contains(&(USBSTS, STS_ALL)));
        assert!(sim.writes.contains(&(portsc(1), PORTSC_CSC)));
        assert!(!sim.writes.iter().any(|&(offset, _)| offset == portsc(2)));
        assert!(!change_cleared, "the ack cleared the connect-change bit");
        assert_eq!(status_after, 0, "the ack cleared the latched status");

        // A quiet entry finds nothing and writes nothing.
        let before = sim.writes.len();
        let mut uhci = Uhci::new(&mut sim, 0xC000);
        let event = uhci.handle_interrupt();
        assert_eq!(
            event,
            InterruptEvent {
                status: 0,
                changed_ports: 0
            }
        );
        drop(uhci);
        assert_eq!(sim.writes.len(), before);
    }
}
