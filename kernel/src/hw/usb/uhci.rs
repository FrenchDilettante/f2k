//! The UHCI (Universal Host Controller Interface) driver's skeleton: one PCI function's bring-up
//! from "found by the scan" to "empty schedule running", with every step reported on COM1.
//!
//! A UHCI function reports PCI class 0x0C0300 (base 0x0C serial bus, subclass 0x03 USB, prog IF
//! 0x00); the probe also claims 0x0C0310, the same pair the plan's B2 row names. Its register
//! block is the I/O BAR (BAR4, base = BAR & 0xFFFC), 32 bytes of 16-bit registers:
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
//! - `0x0C` SOFMOD, `0x10..` PORTSC1..N — one 16-bit port status/control per root-hub port.
//!
//! A frame list entry's low nibble is its type (0 = isochronous TD, 2 = queue head, 4 = TD,
//! 6/7 = terminate) and its bit 1 is the terminate bit: an entry with bit 1 set points at
//! nothing. The skeleton's schedule is every entry terminated — no devices, no hub, no
//! transfers.
//!
//! The register machine is generic over [`Io`], so the host tests run it against a simulated
//! register file and the target against real port I/O. The bring-up sequence ([`bring_up`]) is
//! pure over the register block, the frame list's bus address and memory, and a step reporter;
//! the target's probe ([`target::init`]) supplies the real ports, a common buffer from
//! [`crate::mem::dma`] for the frame list, and the node's routed interrupt (the pin's ISA line,
//! its vector and its level through [`crate::dev::routing`]) for the controller's frame-list
//! interrupt.

// The register map's full bit set and the target probe serve the later slices (hub, transfers);
// the target build sees no caller for all of it yet.
#![cfg_attr(not(test), allow(dead_code))]

use core::fmt;

use crate::hal::Io;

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

/// A frame list entry with its terminate bit (bit 1) set: type 6, a terminate marker. The
/// skeleton's empty schedule is every entry this value.
pub const ENTRY_TERMINATE: u32 = 0x0000_0006;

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

/// One UHCI function's register block, at the I/O base its BAR4 decodes to.
pub struct Uhci<IO> {
    io: IO,
    base: u16,
}

impl<IO: Io> Uhci<IO> {
    /// The register block at I/O `base`.
    pub const fn new(io: IO, base: u16) -> Self {
        Uhci { io, base }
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

/// One bring-up step, reported as the sequence runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The capability registers read at probe: USBCMD and USBSTS as the function left them.
    Capabilities { command: u16, status: u16 },
    /// The controller halted (run bit cleared).
    Halted,
    /// The global reset issued (USBCMD GRESET).
    GlobalReset,
    /// The host controller reset (USBCMD HCRESET) completed or not.
    HostReset { completed: bool },
    /// The frame list built in the common buffer and FRLISTBASE pointed at it.
    FrameList { bus: u32, entries: usize },
    /// The interrupt enables written (USBINTR).
    Interrupts { mask: u16 },
    /// The controller running, at the frame number it reports.
    Running { frame_number: u16 },
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::Capabilities { command, status } => {
                write!(f, "usbcmd {command:#06x} usbsts {status:#06x}")
            }
            Step::Halted => f.write_str("halted"),
            Step::GlobalReset => f.write_str("global reset issued"),
            Step::HostReset { completed } => {
                write!(
                    f,
                    "host controller reset {}",
                    if *completed { "done" } else { "stuck" }
                )
            }
            Step::FrameList { bus, entries } => {
                write!(f, "frame list at {bus:#010x}, {entries} terminate entries")
            }
            Step::Interrupts { mask } => write!(f, "interrupts enabled {mask:#06x}"),
            Step::Running { frame_number } => write!(f, "running, frame {frame_number}"),
        }
    }
}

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

// --- On target: the real ports, the common buffer, the routed pin ------------------------------

#[cfg(target_arch = "x86")]
pub use target::init;

#[cfg(target_arch = "x86")]
mod target {
    use core::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::dev::{routing, DeviceNode, Nodes};
    use crate::hal::Ports;
    use crate::hw::pci::Bar;
    use crate::interrupt::InterruptObject;
    use crate::mem::dma::{self, CommonBuffer};
    use crate::sync::StaticBuf;

    /// How many host controllers the skeleton drives at once.
    pub const MAX_CONTROLLERS: usize = 4;

    /// One claimed controller's state: its interrupt object and its frame list's common buffer
    /// (kept for the controller's lifetime).
    struct Slot {
        object: Option<InterruptObject>,
        frame_list: Option<CommonBuffer>,
    }

    const fn empty_slots() -> [Slot; MAX_CONTROLLERS] {
        [const {
            Slot {
                object: None,
                frame_list: None,
            }
        }; MAX_CONTROLLERS]
    }

    static SLOTS: StaticBuf<[Slot; MAX_CONTROLLERS]> = StaticBuf::new(empty_slots());

    /// Interrupts the service routine acknowledged. The skeleton runs no transfers, so this is
    /// the only count the driver keeps.
    static ACKS: AtomicU32 = AtomicU32::new(0);

    /// The service routine: acknowledge the latched status (USBSTS is write-1-to-clear) and
    /// count. `context` is the controller's I/O base.
    fn service(_object: &InterruptObject, context: usize) -> bool {
        let base = context as u16;
        let mut io = Ports;
        if io.read_word(base + USBSTS) != 0 {
            io.out_word(base + USBSTS, STS_ALL);
            ACKS.fetch_add(1, Ordering::Relaxed);
        }
        true
    }

    /// Bind the UHCI driver to every USB host-controller node of the tree, in enumeration order,
    /// each step of each probe reported on COM1 like the PCI enumeration's.
    pub fn init(nodes: &Nodes) {
        let mut rest: &'static mut [Slot] = SLOTS.take();
        let mut claimed = 0;
        for node in nodes.of_class(CLASS_UHCI).chain(nodes.of_class(CLASS_OHCI)) {
            // Hand the probe one slot at a time, keeping the 'static tail for the next node.
            let Some(index) = rest.iter().position(|slot| slot.object.is_none()) else {
                break;
            };
            let (_, at_and_after) = rest.split_at_mut(index);
            let (slot, after) = at_and_after
                .split_first_mut()
                .expect("the index is in range");
            rest = after;
            if probe_node(node, slot) {
                claimed += 1;
            }
        }
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: {claimed} host controller(s) claimed"
        );
    }

    /// Probe one node: take its I/O BAR4, build the frame list in a common buffer, run the
    /// bring-up over the real ports, and connect the routed pin's vector (the node's interrupt
    /// carries the pin's ISA line, its vector and, through [`routing::line_irql`], its level).
    /// True when the node was claimed.
    fn probe_node(node: &DeviceNode, slot: &'static mut Slot) -> bool {
        let at = |what: &str| {
            crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: {:02x}:{:02x}.{} {what}",
                node.address.bus,
                node.address.dev,
                node.address.func
            )
        };
        let Bar::Io(bar4) = node.bars[4] else {
            at("has no I/O BAR4, not claimed");
            return false;
        };
        let Ok(base) = u16::try_from(bar4) else {
            at("BAR4 does not fit the port space, not claimed");
            return false;
        };
        let Some(frame_list) = dma::allocate(FRAME_LIST_BYTES as u32) else {
            at("no common buffer for the frame list, not claimed");
            return false;
        };
        // The frame list's memory: the common buffer's 4 KiB, page-aligned so the list meets its
        // 16-byte alignment, handed out by the pool layer (the block lives until `dma::free`).
        let entries = crate::mem::pool::block_slice_mut::<u32>(frame_list.va, FRAME_LIST_ENTRIES);
        let mut uhci = Uhci::new(Ports, base);
        let bus = frame_list.bus as u32;
        let mut report = |step: Step| {
            crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: {:02x}:{:02x}.{} BAR4 {base:#06x}: {step}",
                node.address.bus,
                node.address.dev,
                node.address.func
            );
        };
        if bring_up(&mut uhci, bus, entries, &mut report).is_none() {
            dma::free(frame_list.length, frame_list.bus, frame_list.va);
            return false;
        }
        // The frame-list interrupt through the routed pin: the node's vector, the line's level.
        if let Some(interrupt) = node.interrupt {
            let level = routing::line_irql(interrupt.isa_line);
            slot.object = Some(InterruptObject::at_level(
                service,
                base as usize,
                interrupt.vector,
                level,
                false,
                false,
            ));
            let object: &'static InterruptObject = slot.object.as_ref().unwrap();
            if crate::interrupt::connect(object) {
                crate::klog!(
                    Debug,
                    "usb",
                    sos,
                    "usb: {:02x}:{:02x}.{} pin {} irq {} vector {:#04x} connected",
                    node.address.bus,
                    node.address.dev,
                    node.address.func,
                    interrupt.pin,
                    interrupt.isa_line,
                    interrupt.vector
                );
            } else {
                crate::klog!(
                    Debug,
                    "usb",
                    "usb: {:02x}:{:02x}.{} vector {:#04x} connect failed",
                    node.address.bus,
                    node.address.dev,
                    node.address.func,
                    interrupt.vector
                );
            }
        }
        slot.frame_list = Some(frame_list);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    /// A simulated UHCI register file: sixteen 16-bit registers at `base` (the I/O BAR4 block),
    /// with every word/dword write logged. The host controller clears USBCMD's HCRESET bit
    /// itself on the next read, unless `stuck_reset` holds it.
    struct Sim {
        base: u16,
        regs: [u16; 16],
        writes: Vec<(u16, u16)>,
        stuck_reset: bool,
    }

    impl Sim {
        fn new(base: u16) -> Self {
            Sim {
                base,
                regs: [0; 16],
                writes: Vec::new(),
                stuck_reset: false,
            }
        }

        fn index(&self, port: u16) -> usize {
            ((port - self.base) / 2) as usize
        }
    }

    impl Io for Sim {
        fn out(&mut self, port: u16, byte: u8) {
            let index = self.index(port);
            let shift = (port & 1) * 8;
            self.regs[index] = (self.regs[index] & !(0xFF << shift)) | ((byte as u16) << shift);
        }

        fn read(&mut self, port: u16) -> u8 {
            (self.regs[self.index(port)] >> ((port & 1) * 8)) as u8
        }

        fn read_word(&mut self, port: u16) -> u16 {
            // The controller clears the reset bit itself once the reset completes.
            if port == self.base + USBCMD && !self.stuck_reset {
                self.regs[0] &= !CMD_HCRESET;
            }
            self.regs[self.index(port)]
        }

        fn out_word(&mut self, port: u16, word: u16) {
            self.writes.push((port - self.base, word));
            self.regs[self.index(port)] = word;
        }

        fn read_dword(&mut self, port: u16) -> u32 {
            let index = self.index(port);
            u32::from(self.regs[index]) | (u32::from(self.regs[index + 1]) << 16)
        }

        fn out_dword(&mut self, port: u16, value: u32) {
            let index = self.index(port);
            self.writes.push((port - self.base, value as u16));
            self.writes
                .push((port - self.base + 2, (value >> 16) as u16));
            self.regs[index] = value as u16;
            self.regs[index + 1] = (value >> 16) as u16;
        }
    }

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
        assert_ne!(ENTRY_TERMINATE & 0x2, 0, "bit 1 is the terminate bit");
        let mut entries = [0u32; FRAME_LIST_ENTRIES];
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
        let mut entries = [0u32; FRAME_LIST_ENTRIES];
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
            STS_ALL,
            "status cleared (W1C write)"
        );

        // The global reset went out before the host controller reset, and the run bit only
        // after both.
        let writes = &sim.writes;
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
        let mut entries = [0u32; FRAME_LIST_ENTRIES];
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
            entries.iter().all(|&entry| entry == 0),
            "the frame list was not built"
        );
        assert_eq!(
            sim.read_dword(0xC000 + FRLISTBASE),
            0,
            "FRLISTBASE untouched"
        );
    }

    /// The register machine's word and dword accesses land at the base plus the offset.
    #[test]
    fn the_register_accesses_address_the_base_plus_offset() {
        let mut sim = Sim::new(0xC080);
        let frame_number = {
            let mut uhci = Uhci::new(&mut sim, 0xC080);
            uhci.write(USBSTS, 0xAAAA);
            assert_eq!(uhci.read(USBSTS), 0xAAAA);
            uhci.write32(FRLISTBASE, 0xDEAD_BEEF);
            assert_eq!(uhci.read32(FRLISTBASE), 0xDEAD_BEEF);
            uhci.write(FRNUM, 0xFFFF);
            uhci.frame_number()
        };
        assert_eq!(sim.regs[USBSTS as usize / 2], 0xAAAA);
        assert_eq!(sim.regs[FRLISTBASE as usize / 2], 0xBEEF);
        assert_eq!(sim.regs[FRLISTBASE as usize / 2 + 1], 0xDEAD);
        assert_eq!(frame_number, 0x07FF, "only FRNUM bits 0-10 count");
    }
}
