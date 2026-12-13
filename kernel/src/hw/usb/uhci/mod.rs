//! The UHCI (Universal Host Controller Interface) driver: one PCI function's bring-up from
//! "found by the scan" to "empty schedule running with the root hub's ports powered", with every
//! step reported on COM1, and the [`HostController`] implementation the hub, mass-storage and HID
//! slices drive.
//!
//! A UHCI function reports PCI class 0x0C0300 (base 0x0C serial bus, subclass 0x03 USB, prog IF
//! 0x00); the probe also claims 0x0C0310. Its register block is the I/O BAR (BAR4, base = BAR &
//! 0xFFFC), 32 bytes of 16-bit registers:
//!
//! - `0x00` USBCMD — bit 0 Run/Stop, bit 1 HostControllerReset, bit 2 GlobalReset, bit 3 MaxPacket
//!   (0 = 32-byte, 1 = 64-byte max packet), bit 5 ConfigureFlag;
//! - `0x02` USBSTS — bit 0 USBINT, bit 1 USBErrorInterrupt, bit 2 ResumeDetect, bit 3
//!   HostControllerHalted, bit 4 HostSystemError, bit 5 HCHalted; all write-1-to-clear;
//! - `0x04` USBINTR — the interrupt enables: bit 0 ShortPacket, bit 1 InterruptOnComplete, bit 2
//!   Resume, bit 3 Timeout/CRC;
//! - `0x06` FRNUM — the 11-bit frame number (bits 0-10), advancing about once per millisecond;
//! - `0x08` FRLISTBASE — the 32-bit physical base of the frame list: 1024 32-bit entries (4 KiB,
//!   16-byte aligned);
//! - `0x0C` SOFMOD, `0x10..` PORTSC1..N — one 16-bit port status/control per root-hub port, in the
//!   hub class's bit layout ([`super::PORT_*`]).
//!
//! A frame list entry's low bits are its flags: bit 0 set means terminate (the entry points at
//! nothing), bit 1 set means the entry points at a queue head, both clear means a TD. The
//! skeleton's schedule is every entry terminated — no devices, no external hubs, no transfers
//! beyond the frame list running.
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
//! the control-transfer TD chain (SETUP/DATA/STATUS) in the common buffer and reads its
//! completion off the retired TDs, and the [`HostController`] implementation's
//! submit/poll_completion run that seam. [`sim`] is the simulated register file the host tests
//! run the whole machine over, schedule walking included.

// The register map's full bit set, the transfer seam's helpers and the target probe serve the
// later slices (bulk/interrupt transfers, hub, mass storage, HID); the target build sees no
// caller for all of it yet.
#![cfg_attr(not(test), allow(dead_code))]

pub mod td;
pub mod transfer;

use td::Td;

use crate::hal::Io;
// The test harness drives the seam and the transfer types through `use super::*`.
#[cfg(test)]
use crate::hw::usb::{Completion, HostController, InterruptEvent, Transfer, Urb, UrbError};
use crate::hw::usb::{Step, PORT_CHANGE_BITS, PORT_ENABLED, PORT_POWER, PORT_RESET};

// --- The register block (the I/O BAR4 base plus these offsets) --------------------------------

/// USBCMD, the command register.
pub const USBCMD: u16 = 0x00;
/// USBSTS, the status register (write-1-to-clear).
pub const USBSTS: u16 = 0x02;
/// USBINTR, the interrupt enable register.
pub const USBINTR: u16 = 0x04;
/// FRNUM, the frame number register.
pub const FRNUM: u16 = 0x06;
/// FRLISTBASE, the frame list's 32-bit physical base.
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
/// USBCMD bit 1: HostControllerReset (write 1; the controller clears it when done).
pub const CMD_HCRESET: u16 = 1 << 1;
/// USBCMD bit 2: GlobalReset (write 1 to reset the whole controller).
pub const CMD_GRESET: u16 = 1 << 2;
/// USBCMD bit 3: MaxPacket (1 = 64-byte max packet, 0 = 32).
pub const CMD_MAXPACKET64: u16 = 1 << 3;
/// USBCMD bit 5: ConfigureFlag.
pub const CMD_CONFIGURE: u16 = 1 << 5;

/// USBSTS bit 0: an interrupt occurred.
pub const STS_USBINT: u16 = 1 << 0;
/// USBSTS bit 1: a USB error interrupt.
pub const STS_USBERR: u16 = 1 << 1;
/// USBSTS bit 2: resume detect.
pub const STS_RESUME: u16 = 1 << 2;
/// USBSTS bit 3: host controller halted.
pub const STS_HC_HALTED: u16 = 1 << 3;
/// USBSTS bit 4: host system error.
pub const STS_HS_ERROR: u16 = 1 << 4;
/// USBSTS bit 5: HC halted.
pub const STS_HCHALTED: u16 = 1 << 5;
/// Every USBSTS bit (write-1-to-clear, so writing all ones clears the register).
pub const STS_ALL: u16 = 0x003F;

/// USBINTR bit 0: short packet interrupt.
pub const INTR_SHORT_PACKET: u16 = 1 << 0;
/// USBINTR bit 1: interrupt on complete.
pub const INTR_IOC: u16 = 1 << 1;
/// USBINTR bit 2: resume interrupt.
pub const INTR_RESUME: u16 = 1 << 2;
/// USBINTR bit 3: timeout/CRC interrupt.
pub const INTR_TIMEOUT_CRC: u16 = 1 << 3;
/// Every USBINTR enable: the skeleton enables all four sources.
pub const INTR_ALL: u16 = 0x000F;

/// FRNUM's frame number field (bits 0-10).
pub const FRAME_NUMBER_MASK: u16 = 0x07FF;

// --- The frame list ----------------------------------------------------------------------------

/// The frame list's entries: 1024.
pub const FRAME_LIST_ENTRIES: usize = 1024;
/// The frame list's size in bytes: 4 KiB, so a page-aligned common buffer holds it.
pub const FRAME_LIST_BYTES: usize = FRAME_LIST_ENTRIES * 4;

/// The schedule's TD slots in the common buffer: enough for one outstanding control transfer's
/// chain (SETUP/DATA/STATUS) with room to spare.
pub const TD_SLOTS: usize = 8;
/// The TD area's size in bytes, right after the frame list in the common buffer (the frame
/// list's 4 KiB keeps the TDs 16-byte aligned).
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

/// How many times [`Uhci::host_reset`] polls USBCMD for the reset bit to clear before giving up.
const RESET_POLLS: u32 = 1000;

/// One UHCI function's register block, at the I/O base its BAR4 decodes to, with the schedule
/// it runs: the frame list (the common buffer at bus address `frame_list_bus`, its memory
/// `frame_list`), the TD array (at `tds_bus`, memory `tds`) and the packet staging buffer (at
/// `data_bus`, memory `data`), plus the one outstanding transfer, if any.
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
        }
    }

    /// The register block at I/O `base`, running the full schedule out of one common buffer:
    /// the frame list at bus address `frame_list_bus` (memory `entries`), the TD array at
    /// `tds_bus` (memory `tds`), the packet staging buffer at `data_bus` (memory `data`).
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

    /// Halt the controller: the run bit cleared.
    pub fn halt(&mut self) {
        let command = self.command() & !CMD_RUN;
        self.write(USBCMD, command);
    }

    /// The global reset: USBCMD's GRESET bit set.
    pub fn global_reset(&mut self) {
        let command = self.command() | CMD_GRESET;
        self.write(USBCMD, command);
    }

    /// The host controller reset: USBCMD's HCRESET bit written, then polled until the
    /// controller clears it. False when it never clears (a dead controller).
    pub fn host_reset(&mut self) -> bool {
        self.write(USBCMD, CMD_HCRESET);
        for _ in 0..RESET_POLLS {
            if self.command() & CMD_HCRESET == 0 {
                return true;
            }
        }
        false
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

    /// Start the controller: the run bit set.
    pub fn run(&mut self) {
        let command = self.command() | CMD_RUN;
        self.write(USBCMD, command);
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
/// registers, halt, issue the global reset then the host controller reset, build the frame list
/// in `entries` (the common buffer at bus address `frame_list_bus`), point FRLISTBASE at it,
/// enable the frame-list interrupt sources, and start the controller. Each step is reported
/// through `report`. None when the host controller reset never completes.
pub fn bring_up<IO: Io>(
    uhci: &mut Uhci<IO>,
    frame_list_bus: u32,
    entries: &mut [u32],
    report: &mut dyn FnMut(Step),
) -> Option<BringUp> {
    let command = uhci.command();
    let status = uhci.status();
    report(Step::Capabilities { command, status });

    uhci.halt();
    report(Step::Halted);

    uhci.global_reset();
    report(Step::GlobalReset);

    let completed = uhci.host_reset();
    report(Step::HostReset { completed });
    if !completed {
        return None;
    }
    uhci.clear_status();

    fill_frame_list(entries);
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

    use super::sim::Sim;
    use super::*;
    use crate::hw::usb::{PORT_CONNECT_CHANGE, PORT_CURRENT_CONNECT, PORT_POWER};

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

    /// Bring-up reads the capability registers, halts, issues the global reset then the host
    /// controller reset, builds the frame list, enables the interrupts, and starts the
    /// controller — each step reported in order, and the registers left as the steps say.
    #[test]
    fn bring_up_resets_builds_the_frame_list_and_runs() {
        let mut sim = Sim::new(0xC000);
        // The firmware left the controller running with a latched interrupt.
        sim.regs[USBCMD as usize / 2] = CMD_RUN | CMD_CONFIGURE;
        sim.regs[USBSTS as usize / 2] = STS_USBINT | STS_HCHALTED;
        sim.regs[FRNUM as usize / 2] = 0x0123;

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
                    status: STS_USBINT | STS_HCHALTED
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
                status: STS_USBINT | STS_HCHALTED,
                frame_number: 0,
                frame_list_bus: 0x0050_0000,
            }
        );

        // The frame list was filled and FRLISTBASE pointed at its bus address (a dword write).
        assert!(entries.iter().all(|&entry| entry == ENTRY_TERMINATE));
        assert_eq!(sim.read_dword(0xC000 + FRLISTBASE), 0x0050_0000);
        // The frame counter was zeroed, the interrupts enabled, the run bit set last.
        assert_eq!(sim.regs[FRNUM as usize / 2], 0);
        assert_eq!(sim.regs[USBINTR as usize / 2], INTR_ALL);
        assert_ne!(sim.regs[USBCMD as usize / 2] & CMD_RUN, 0);
        assert_eq!(
            sim.regs[USBSTS as usize / 2],
            0,
            "status cleared (the W1C write of every bit went out)"
        );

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
            assert_eq!(uhci.read32(FRLISTBASE), 0xDEAD_BEEF);
            uhci.write(FRNUM, 0xFFFF);
            uhci.frame_number()
        };
        assert_eq!(sim.regs[SOFMOD as usize / 2], 0xAAAA);
        assert_eq!(sim.regs[FRLISTBASE as usize / 2], 0xBEEF);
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

    /// The trait's port operations write the port's status/control: power on and off, enable
    /// on and off, and the reset (set, then polled until the simulated controller clears it).
    #[test]
    fn the_port_operations_write_the_port_status_control() {
        let mut sim = Sim::new(0xC000);
        sim.set_portsc(1, PORT_CURRENT_CONNECT | PORT_POWER);
        let observed = {
            let mut uhci = Uhci::new(&mut sim, 0xC000);
            assert_eq!(HostController::port_count(&uhci), ROOT_HUB_PORTS);
            // Power off, then back on.
            HostController::port_power(&mut uhci, 1, false);
            let powered_after_off = uhci.port_status(1).powered();
            HostController::port_power(&mut uhci, 1, true);
            let powered_after_on = uhci.port_status(1).powered();
            // Reset: the reset bit goes out and the simulated controller clears it on the next
            // read, so the reset completes.
            let reset_ok = HostController::port_reset(&mut uhci, 1);
            let status = uhci.port_status(1);
            let (enabled_after_reset, enable_change) = (status.enabled(), status.enable_change());
            // Enable off and on again.
            HostController::port_enable(&mut uhci, 1, false);
            let enabled_after_off = uhci.port_status(1).enabled();
            HostController::port_enable(&mut uhci, 1, true);
            let enabled_after_on = uhci.port_status(1).enabled();
            (
                powered_after_off,
                powered_after_on,
                reset_ok,
                enabled_after_reset,
                enable_change,
                enabled_after_off,
                enabled_after_on,
            )
        };
        let (
            powered_after_off,
            powered_after_on,
            reset_ok,
            enabled_after_reset,
            enable_change,
            enabled_after_off,
            enabled_after_on,
        ) = observed;
        assert!(!powered_after_off, "power off cleared the power bit");
        assert!(powered_after_on);
        assert!(reset_ok);
        assert!(
            enabled_after_reset && enable_change,
            "the reset enabled the port"
        );
        assert!(!enabled_after_off);
        assert!(enabled_after_on);
        // The power-off write kept the rest of the register and cleared only the power bit.
        assert!(sim.writes.contains(&(portsc(1), PORT_CURRENT_CONNECT)));
        // The reset write carried the power bit and set the reset bit.
        assert!(sim
            .writes
            .contains(&(portsc(1), PORT_CURRENT_CONNECT | PORT_POWER | PORT_RESET)));
    }

    /// The interrupt entry acknowledges the latched status (the frame-list interrupt) and
    /// each root-hub port's change bits (the status-change path), and reports both.
    #[test]
    fn the_interrupt_entry_acks_the_status_and_the_port_changes() {
        let mut sim = Sim::new(0xC000);
        sim.regs[USBSTS as usize / 2] = STS_USBINT;
        sim.set_portsc(1, PORT_CURRENT_CONNECT | PORT_CONNECT_CHANGE);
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
        // acknowledged (written back as read, so it clears); port 2 was left alone.
        assert!(sim.writes.contains(&(USBSTS, STS_ALL)));
        assert!(sim
            .writes
            .contains(&(portsc(1), PORT_CURRENT_CONNECT | PORT_CONNECT_CHANGE)));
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

    /// Unsupported submissions stay refused: a non-control endpoint (bulk/interrupt/isochronous
    /// are the later slices), a second submit while one transfer is outstanding, and a
    /// controller built without a schedule all return [`UrbError::Unsupported`].
    #[test]
    fn unsupported_transfers_are_refused() {
        let mut sim = Sim::new(0xC000);
        let mut uhci = Uhci::new(&mut sim, 0xC000);
        let mut buffer = [0u8; 8];
        let urb = Urb {
            address: 1,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        assert_eq!(
            HostController::submit(&mut uhci, &urb),
            Err(UrbError::Unsupported),
            "endpoint 1 is not the control endpoint"
        );
        assert_eq!(HostController::poll_completion(&mut uhci, &mut []), None);
        assert!(HostController::reset(&mut uhci));

        // A control transfer on a controller without a schedule is refused too.
        let mut buffer = [0u8; 8];
        let urb = Urb {
            address: 1,
            endpoint: 0x00,
            transfer: Transfer::Out(&buffer),
        };
        assert_eq!(
            HostController::submit(&mut uhci, &urb),
            Err(UrbError::Unsupported)
        );
    }

    /// The full transfer seam over the simulated controller: submit links the control
    /// transfer's TD chain into the frame list at the current frame, the simulated controller
    /// retires the chain on the next frame (latching USBSTS), the interrupt entry acknowledges
    /// it, and poll_completion reports the completion exactly once.
    #[test]
    fn a_control_transfer_completes_through_the_frame_list() {
        let mut sim = Sim::new(0xC000);
        let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        sim.attach_schedule(&mut entries, &mut tds, 0x0050_1000);
        sim.regs[FRNUM as usize / 2] = 3;
        const TDS_BUS: u32 = 0x0050_1000;
        const DATA_BUS: u32 = 0x0050_2000;

        let mut uhci = Uhci::with_schedule(
            &mut sim,
            0xC000,
            0x0050_0000,
            &mut entries,
            TDS_BUS,
            &mut tds,
            DATA_BUS,
            &mut data,
        );
        let mut buffer = [0u8; 8 + 4];
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x04, 0x00]);
        let urb = Urb {
            address: 1,
            endpoint: 0x80,
            transfer: Transfer::In(&mut buffer),
        };
        HostController::submit(&mut uhci, &urb).expect("the control transfer is accepted");
        // The chain is linked at the next frame (4, the current is 3), the other entries
        // untouched.
        assert_eq!(uhci.io_mut().frame_entry(4), TDS_BUS | td::ENTRY_TD);
        assert_eq!(uhci.io_mut().frame_entry(3), ENTRY_TERMINATE);
        // A second submit while one is outstanding is refused.
        assert_eq!(
            HostController::submit(&mut uhci, &urb),
            Err(UrbError::Unsupported)
        );
        assert_eq!(
            HostController::poll_completion(&mut uhci, &mut []),
            None,
            "still active"
        );

        // The simulated controller runs the current frame (3, a terminate entry), then the
        // next (4): the chain retires, USBSTS latches.
        uhci.io_mut().run_frame();
        assert_eq!(
            HostController::poll_completion(&mut uhci, &mut []),
            None,
            "the chain's frame has not run yet"
        );
        uhci.io_mut().run_frame();
        assert_eq!(
            uhci.io_mut().read_word(0xC000 + USBSTS),
            STS_USBINT,
            "the IOC TD latched USBINT"
        );

        // The interrupt entry acknowledges the latched status.
        let event = HostController::handle_interrupt(&mut uhci);
        assert_eq!(event.status, u32::from(STS_USBINT));
        assert_eq!(uhci.io_mut().read_word(0xC000 + USBSTS), 0, "acked (W1C)");
        // The completion is reported once.
        let completion = HostController::poll_completion(&mut uhci, &mut [])
            .expect("the retired chain completed");
        assert_eq!(
            HostController::poll_completion(&mut uhci, &mut []),
            None,
            "reported once"
        );
        drop(uhci);

        assert_eq!(
            completion,
            Completion {
                address: 1,
                endpoint: 0x80,
                status: crate::hw::usb::CompletionStatus::Completed,
                transferred: 4,
            }
        );
        // The chain was unlinked from the frame list.
        assert_eq!(entries[4], ENTRY_TERMINATE);
        // The SETUP packet was staged at the buffer's start.
        assert_eq!(
            &data[..8],
            &[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x04, 0x00]
        );
    }

    /// A control IN transfer copies the data stage back into the caller's URB buffer when the
    /// completion is polled: the simulated device's response lands in the staging buffer, and
    /// poll_completion fills the buffer's bytes after the SETUP packet. A short response moves
    /// only the bytes that arrived.
    #[test]
    fn control_in_copies_the_data_stage_back_to_the_caller() {
        let mut sim = Sim::new(0xC000);
        let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        sim.attach_schedule(&mut entries, &mut tds, 0x0050_1000);
        sim.attach_data(&mut data, 0x0050_2000);
        const TDS_BUS: u32 = 0x0050_1000;
        const DATA_BUS: u32 = 0x0050_2000;
        let mut uhci = Uhci::with_schedule(
            &mut sim,
            0xC000,
            0x0050_0000,
            &mut entries,
            TDS_BUS,
            &mut tds,
            DATA_BUS,
            &mut data,
        );

        // Run one 18-byte control-IN GET_DESCRIPTOR device against the queued response.
        let mut run_in = |response: &[u8]| {
            uhci.io_mut().queue_response(response);
            let mut buffer = [0xAAu8; 8 + 18];
            buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00]);
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer),
            };
            HostController::submit(&mut uhci, &urb).expect("accepted");
            // The chain is linked at the next frame: run the current, then the next.
            uhci.io_mut().run_frame();
            uhci.io_mut().run_frame();
            // The poll takes the live URB data stage, so the copy-back lands in `buffer`.
            let completion = HostController::poll_completion(&mut uhci, &mut buffer[8..])
                .expect("the chain completed");
            (completion, buffer)
        };

        // The device answers the 18-byte device-descriptor request with 18 bytes.
        let response: [u8; 18] = [
            0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40, 0x6B, 0x1D, 0x01, 0x00, 0x02, 0x03,
            0x01, 0x02, 0x00, 0x01,
        ];
        let (completion, buffer) = run_in(&response);
        assert_eq!(completion.transferred, 18);
        assert_eq!(
            &buffer[8..],
            &response,
            "the data stage landed in the caller's buffer"
        );
        assert_eq!(
            &buffer[..8],
            &[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00],
            "the SETUP packet is untouched"
        );

        // A short response (8 of the requested 18 bytes) moves only the 8 bytes that arrived.
        let short: [u8; 8] = [0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40];
        let (completion, buffer) = run_in(&short);
        assert_eq!(
            completion.transferred, 8,
            "the short packet's actual length"
        );
        assert_eq!(&buffer[8..16], &short);
        assert!(
            buffer[16..].iter().all(|&b| b == 0xAA),
            "only the arrived bytes were copied"
        );
    }

    /// The error mapping end to end: a stalled, babbled and CRC/timeout TD chain each complete
    /// with the matching status (and the error interrupt latched for the interrupt entry).
    #[test]
    fn retired_error_tds_map_to_the_completion_status() {
        for (fault, expected) in [
            (sim::Fault::Stall, crate::hw::usb::CompletionStatus::Stalled),
            (sim::Fault::Babble, crate::hw::usb::CompletionStatus::Error),
            (
                sim::Fault::CrcTimeout,
                crate::hw::usb::CompletionStatus::Error,
            ),
        ] {
            let mut sim = Sim::new(0xC000);
            let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
            let mut tds = [Td::default(); TD_SLOTS];
            let mut data = [0u8; DATA_BYTES];
            sim.attach_schedule(&mut entries, &mut tds, 0x0050_1000);
            const TDS_BUS: u32 = 0x0050_1000;
            const DATA_BUS: u32 = 0x0050_2000;
            let mut uhci = Uhci::with_schedule(
                &mut sim,
                0xC000,
                0x0050_0000,
                &mut entries,
                TDS_BUS,
                &mut tds,
                DATA_BUS,
                &mut data,
            );
            let mut buffer = [0u8; 8];
            buffer.copy_from_slice(&[0x00, 0x05, 0x07, 0x00, 0x00, 0x00, 0x00, 0x00]);
            let urb = Urb {
                address: 7,
                endpoint: 0x00,
                transfer: Transfer::Out(&buffer),
            };
            HostController::submit(&mut uhci, &urb).expect("accepted");
            uhci.io_mut().set_fault(Some(fault));
            // The chain is linked at the next frame: run the current (a terminate entry),
            // then the next, where the faulted chain retires.
            uhci.io_mut().run_frame();
            uhci.io_mut().run_frame();
            assert_eq!(
                uhci.io_mut().read_word(0xC000 + USBSTS),
                STS_USBERR,
                "the fault latched the error interrupt"
            );
            let completion = HostController::poll_completion(&mut uhci, &mut [])
                .expect("the faulted chain completed");
            assert_eq!(completion.status, expected, "{fault:?}");
            assert_eq!(completion.address, 7);
            assert_eq!(HostController::poll_completion(&mut uhci, &mut []), None);
        }
    }
}
