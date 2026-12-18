//! The xHCI (eXtensible Host Controller Interface) driver: one PCI function's bring-up from
//! "found by the scan" to a running controller with its root hub's ports powered, and the
//! [`HostController`] implementation the hub, mass-storage and HID class drivers build on.
//!
//! An xHCI function reports PCI class 0x0C0330 (base 0x0C serial bus, subclass 0x03 USB, prog
//! IF 0x30). Its register block is the memory BAR0, in four windows located through the
//! capability registers: the capability registers themselves (from the BAR base), the
//! operational registers (at CAPLENGTH), the runtime registers (at RTSOFF) and the doorbell
//! registers (at DBOFF). The driver is generic over [`Mmio`], so the host tests run it against
//! a simulated register file and the target against the mapped BAR.
//!
//! The controller's data structures live in one common buffer ([`Layout`]): the device context
//! base address array (DCBAA), the command ring, the event ring and its segment table, the
//! control-transfer staging buffer, and per device slot the device context, the input context,
//! endpoint 0's transfer ring and the extra endpoints' transfer rings. Bring-up
//! ([`Xhci::bring_up`]) halts the controller, resets it, programmes the slot count, the DCBAA, the
//! command ring and the event ring, and sets the run bit. Transfers run on endpoint 0's ring per
//! slot: [`trb`] builds the TRBs, [`ring`] marches the producer, [`context`] writes the slot and
//! endpoint contexts, and the [`HostController`] seam in [`seam`] turns the enumeration path's URBs
//! into ring traffic — including the xHCI way of setting an address: a SET_ADDRESS request is
//! answered with an address-device command instead of going out on the bus. [`sim`] is the
//! simulated controller the host tests run the whole machine over.
//!
//! This change covers the controller bring-up, the root-hub ports, device slot allocation,
//! control transfers and the bulk endpoints the mass-storage class driver runs over them
//! (configure-endpoint, the endpoint rings, normal TRBs). Interrupt endpoints (the HID class
//! driver over xHCI) are refused at submission until their work lands — their polling interval
//! is not programmed yet — as are devices behind external hubs and interrupt-driven operation.

// The register map's full bit set and the layout's less-used regions serve later work;
// the target build sees no caller for all of it yet.
#![cfg_attr(not(test), allow(dead_code))]

mod command;
pub mod context;
mod controller;
pub mod ring;
mod seam;
mod sniff;
pub mod trb;

#[cfg(test)]
pub(crate) mod sim;
#[cfg(target_arch = "x86")]
mod target;

pub use controller::Xhci;
#[cfg(target_arch = "x86")]
pub use target::init;

/// The wait hook the driver's timed sequences go through, shared with the UHCI driver: real
/// time on target (the performance counter), simulated time in the host tests.
pub use crate::hw::usb::uhci::delay::Delay;
use crate::hw::usb::{
    PortStatus,
    PORT_CHANGE_BITS,
    PORT_CONNECT_CHANGE,
    PORT_CURRENT_CONNECT,
    PORT_ENABLED,
    PORT_ENABLE_CHANGE,
    PORT_LOW_SPEED,
    PORT_POWER,
    PORT_RESET,
    PORT_SUSPEND,
};

/// The xHCI class code: base 0x0C, subclass 0x03, prog IF 0x30.
pub const CLASS_XHCI: u32 = 0x0C_03_30;

/// Whether a node's 24-bit class code is one this driver probes.
pub fn is_host_controller(class_code: u32) -> bool {
    class_code == CLASS_XHCI
}

// --- The register block ------------------------------------------------------------------------

/// Access to the controller's memory-mapped registers, at byte offsets from the BAR base.
pub trait Mmio {
    /// Read the 32-bit register at `offset`.
    fn read32(&mut self, offset: u32) -> u32;
    /// Write the 32-bit register at `offset`.
    fn write32(&mut self, offset: u32, value: u32);
}

/// Any mutable reference to a register access is a register access.
impl<T: Mmio + ?Sized> Mmio for &mut T {
    fn read32(&mut self, offset: u32) -> u32 {
        (**self).read32(offset)
    }

    fn write32(&mut self, offset: u32, value: u32) {
        (**self).write32(offset, value)
    }
}

// Capability registers (from the BAR base).
/// CAPLENGTH (byte at 0x00): the operational registers' offset. The first dword's high u16 is
/// HCIVERSION (byte offset 0x02), the interface version, BCD.
pub const CAP_CAPLENGTH: u32 = 0x00;
/// HCSPARAMS1 (0x04): slots (bits 7:0), interrupters (bits 18:8), ports (bits 31:24).
pub const CAP_HCSPARAMS1: u32 = 0x04;
/// HCSPARAMS2 (0x08): the 10-bit scratchpad buffer count, Hi in bits 25:21, Lo in bits 31:27.
pub const CAP_HCSPARAMS2: u32 = 0x08;
/// HCCPARAMS1 (0x10): 64-bit addressing (bit 0), context size (bit 2), xECP (bits 31:16).
pub const CAP_HCCPARAMS1: u32 = 0x10;
/// DBOFF (0x14): the doorbell registers' offset.
pub const CAP_DBOFF: u32 = 0x14;
/// RTSOFF (0x18): the runtime registers' offset.
pub const CAP_RTSOFF: u32 = 0x18;

// Operational registers (from CAPLENGTH).
/// USBCMD (0x00).
pub const OP_USBCMD: u32 = 0x00;
/// USBSTS (0x04).
pub const OP_USBSTS: u32 = 0x04;
/// PAGESIZE (0x08): bit n set means a page size of 2^(n+12).
pub const OP_PAGESIZE: u32 = 0x08;
/// DNCTRL (0x14).
pub const OP_DNCTRL: u32 = 0x14;
/// CRCR (0x18): the command ring pointer, 64-bit.
pub const OP_CRCR: u32 = 0x18;
/// DCBAAP (0x30): the device context base address array pointer, 64-bit.
pub const OP_DCBAAP: u32 = 0x30;
/// CONFIG (0x38): the enabled device slot count (bits 7:0).
pub const OP_CONFIG: u32 = 0x38;
/// PORTSC (0x400): one 32-bit port status/control per port, 0x10 bytes apart.
pub const OP_PORTSC: u32 = 0x400;

/// The PORTSC register of root-hub port `port` (1-based), as an offset from the operational
/// base.
pub const fn portsc_offset(port: u8) -> u32 {
    OP_PORTSC + 0x10 * (port as u32 - 1)
}

/// The context index (DCI) of a USB endpoint address (bit 7 set for an IN endpoint): endpoint 0
/// is DCI 1, endpoint `n` OUT is DCI 2n, endpoint `n` IN is DCI 2n+1. The endpoint number is the
/// address's low four bits; the reserved bits 6:4 of a device-supplied bEndpointAddress are
/// masked off so they cannot inflate the DCI.
pub(crate) fn dci_of(endpoint: u8) -> u8 {
    let number = endpoint & 0x0F;
    if number == 0 {
        1
    } else {
        number * 2 + u8::from(endpoint & 0x80 != 0)
    }
}

// Runtime registers (from RTSOFF), interrupter 0.
/// IMAN (0x20): interrupt management; bit 0 interrupt pending, bit 1 interrupt enable.
pub const RUN_IMAN: u32 = 0x20;
/// IMOD (0x24): interrupt moderation.
pub const RUN_IMOD: u32 = 0x24;
/// ERSTSZ (0x28): the event ring segment table size.
pub const RUN_ERSTSZ: u32 = 0x28;
/// ERSTBA (0x30): the event ring segment table base address, 64-bit.
pub const RUN_ERSTBA: u32 = 0x30;
/// ERDP (0x38): the event ring dequeue pointer, 64-bit; bit 3 is the event-handler-busy flag.
pub const RUN_ERDP: u32 = 0x38;

/// USBCMD bit 0: run/stop.
pub const CMD_RUN: u32 = 1 << 0;
/// USBCMD bit 1: host controller reset (self-clearing).
pub const CMD_HCRST: u32 = 1 << 1;
/// USBCMD bit 2: interrupt enable.
pub const CMD_INTE: u32 = 1 << 2;

/// USBSTS bit 0: host controller halted (read-only).
pub const STS_HCH: u32 = 1 << 0;
/// USBSTS bit 1: host system error.
pub const STS_HSE: u32 = 1 << 1;
/// USBSTS bit 2: event interrupt.
pub const STS_EINT: u32 = 1 << 2;
/// USBSTS bit 3: port change detect.
pub const STS_PCD: u32 = 1 << 3;
/// USBSTS bit 6: save/restore error.
pub const STS_SRE: u32 = 1 << 6;
/// USBSTS bit 11: controller not ready.
pub const STS_CNR: u32 = 1 << 11;
/// USBSTS bit 12: host controller error.
pub const STS_HCE: u32 = 1 << 12;
/// The USBSTS bits that are write-1-to-clear.
pub const STS_ACK: u32 = STS_HSE | STS_EINT | STS_PCD | STS_SRE | STS_HCE;

/// CRCR bit 0: ring cycle state.
pub const CRCR_RCS: u32 = 1 << 0;
/// CRCR bit 1: command stop.
pub const CRCR_CS: u32 = 1 << 1;
/// CRCR bit 2: command abort.
pub const CRCR_CA: u32 = 1 << 2;
/// CRCR bit 3: command ring running (read-only).
pub const CRCR_CRR: u32 = 1 << 3;

/// ERDP bit 3: event handler busy.
pub const ERDP_EHB: u32 = 1 << 3;

/// IMAN bit 1: interrupt enable.
pub const IMAN_IE: u32 = 1 << 1;

// PORTSC bits.
/// Current connect status (read-only).
pub const PORTSC_CCS: u32 = 1 << 0;
/// Port enabled/disabled. Writing 1 disables the port; the controller sets it when a reset
/// completes on a connected port.
pub const PORTSC_PED: u32 = 1 << 1;
/// Port reset. Writing 1 resets the port; the controller clears it when the reset completes.
pub const PORTSC_PR: u32 = 1 << 4;
/// The port link state field (bits 8:5).
pub const PORTSC_PLS_MASK: u32 = 0xF << 5;
/// Port power (read/write).
pub const PORTSC_PP: u32 = 1 << 9;
/// The port speed id field (bits 13:10).
pub const PORTSC_SPEED_MASK: u32 = 0xF << 10;
/// The port indicator control field (bits 15:14).
pub const PORTSC_PIC_MASK: u32 = 0x3 << 14;
/// Port link state write strobe (bit 16).
pub const PORTSC_LWS: u32 = 1 << 16;
/// Connect status change (write-1-to-clear).
pub const PORTSC_CSC: u32 = 1 << 17;
/// Port enabled/disabled change (write-1-to-clear).
pub const PORTSC_PEC: u32 = 1 << 18;
/// Warm reset change (write-1-to-clear).
pub const PORTSC_WRC: u32 = 1 << 19;
/// Over-current change (write-1-to-clear).
pub const PORTSC_OCC: u32 = 1 << 20;
/// Port reset change (write-1-to-clear).
pub const PORTSC_PRC: u32 = 1 << 21;
/// Port link state change (write-1-to-clear).
pub const PORTSC_PLC: u32 = 1 << 22;
/// Config error change (write-1-to-clear).
pub const PORTSC_CEC: u32 = 1 << 23;
/// Every PORTSC change bit.
pub const PORTSC_CHANGE: u32 =
    PORTSC_CSC | PORTSC_PEC | PORTSC_WRC | PORTSC_OCC | PORTSC_PRC | PORTSC_PLC | PORTSC_CEC;
/// The PORTSC bits a read-modify-write preserves (power and indicator); every other writable
/// bit is written as read, and the change bits as zero (left alone).
pub const PORTSC_PRESERVE: u32 = PORTSC_PP | PORTSC_PIC_MASK;

/// Port speed id 1: full speed (12 Mbit/s).
pub const SPEED_FULL: u8 = 1;
/// Port speed id 2: low speed (1.5 Mbit/s).
pub const SPEED_LOW: u8 = 2;
/// Port speed id 3: high speed (480 Mbit/s).
pub const SPEED_HIGH: u8 = 3;
/// Port speed id 4: SuperSpeed (5 Gbit/s).
pub const SPEED_SUPER: u8 = 4;

/// Port link state 0: U0 (enabled).
pub const PLS_U0: u32 = 0;
/// Port link state 3: U3 (suspended).
pub const PLS_U3: u32 = 3;

// --- The geometry ------------------------------------------------------------------------------

/// How many device slots this driver enables, however many the controller offers: the common
/// buffer carries per-slot contexts for this many.
pub const MAX_SLOTS: usize = 8;
/// The command ring's usable TRBs (plus its link TRB).
pub const CMD_ENTRIES: usize = 16;
/// The event ring's TRBs.
pub const EVENT_ENTRIES: usize = 64;
/// An endpoint 0 transfer ring's usable TRBs (plus its link TRB).
pub const EP0_ENTRIES: usize = 32;
/// The extra endpoint rings each slot carries beside endpoint 0's: DCIs 2 through 7, endpoint
/// numbers 1-3 in both directions — enough for a mass-storage device's bulk pair and a HID
/// device's interrupt endpoint.
pub const EP_RINGS: usize = 6;
/// An extra endpoint's transfer ring usable TRBs (plus its link TRB): one transfer occupies one
/// normal TRB, so a handful of outstanding transfers always fits.
pub const EP_ENTRIES: usize = 16;
/// How many endpoint descriptors a slot remembers from the configuration-descriptor sniffs,
/// waiting for their first transfer to configure them.
pub const MAX_SNIFFED: usize = 8;
/// The control-transfer staging buffer's size in bytes: the largest data stage one transfer
/// runs.
pub const STAGING_BYTES: usize = 2048;

/// How long a wait polls between register reads, in µs.
pub const POLL_US: u32 = 1_000;
/// The longest the halt waits for the controller to stop, in µs.
pub const HALT_WAIT_US: u32 = 100_000;
/// The longest the reset waits for the controller, in µs.
pub const RESET_WAIT_US: u32 = 500_000;
/// The longest a port reset waits for the port, in µs.
pub const PORT_RESET_WAIT_US: u32 = 500_000;
/// The longest a command waits for its completion, in µs: a whole control transaction, which
/// an address-device command involves.
pub const COMMAND_WAIT_US: u32 = 5_000_000;
/// The wait after powering a port on, in µs.
pub const PORT_POWER_DELAY_US: u32 = 20_000;

/// The controller's geometry, read from its capability registers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    /// The interface version (HCIVERSION), BCD.
    pub version: u16,
    /// The operational registers' offset (CAPLENGTH).
    pub cap_length: u32,
    /// The doorbell registers' offset (DBOFF).
    pub dboff: u32,
    /// The runtime registers' offset (RTSOFF).
    pub rtsoff: u32,
    /// How many root-hub ports the controller carries.
    pub ports: u8,
    /// How many device slots the controller offers.
    pub slots: u8,
    /// How many interrupters the controller offers.
    pub interrupters: u16,
    /// How many scratchpad buffers the controller needs: the 10-bit Max Scratchpad Buffers
    /// count (0..=1023) HCSPARAMS2 splits into its Hi and Lo halves.
    pub scratchpads: u16,
    /// The context entry size in bytes (32 or 64).
    pub context_size: usize,
    /// Whether the controller addresses memory above 4 GiB.
    pub addr64: bool,
    /// The extended capability list's offset from the BAR base (0: none).
    pub xecp: u32,
    /// The controller's page size in bytes (PAGESIZE).
    pub page_size: u32,
}

impl Geometry {
    /// Read the geometry from the controller's capability registers. None when the registers
    /// answer nonsense (no ports, no slots, no page size).
    pub fn read<M: Mmio>(mmio: &mut M) -> Option<Self> {
        let first = mmio.read32(CAP_CAPLENGTH);
        let cap_length = first & 0xFF;
        // CAPLENGTH offsets the operational registers, which are dword-aligned structures: a
        // value that is zero or not dword-aligned would make every operational read unaligned.
        if cap_length == 0 || cap_length % 4 != 0 {
            return None;
        }
        // HCIVERSION is the first dword's high u16 (byte offset 0x02), not a dword of its own.
        let version = (first >> 16) as u16;
        let hcs1 = mmio.read32(CAP_HCSPARAMS1);
        let hcs2 = mmio.read32(CAP_HCSPARAMS2);
        let hcc1 = mmio.read32(CAP_HCCPARAMS1);
        // DBOFF and RTSOFF carry reserved low bits (1:0 and 4:0); mask them so the offsets
        // used for every later access stay aligned.
        let dboff = mmio.read32(CAP_DBOFF) & !0x3;
        let rtsoff = mmio.read32(CAP_RTSOFF) & !0x1F;
        let page_bits = mmio.read32(cap_length + OP_PAGESIZE);
        let geometry = Geometry {
            version,
            cap_length,
            dboff,
            rtsoff,
            ports: (hcs1 >> 24) as u8,
            slots: (hcs1 & 0xFF) as u8,
            interrupters: ((hcs1 >> 8) & 0x3FF) as u16,
            // Hi (bits 25:21) is the high half of the count, Lo (bits 31:27) the low half.
            scratchpads: ((((hcs2 >> 21) & 0x1F) << 5) | ((hcs2 >> 27) & 0x1F)) as u16,
            context_size: if hcc1 & (1 << 2) != 0 { 64 } else { 32 },
            addr64: hcc1 & 1 != 0,
            xecp: (hcc1 >> 16) << 2,
            page_size: if page_bits == 0 {
                0
            } else {
                1 << (12 + page_bits.trailing_zeros())
            },
        };
        (geometry.ports > 0 && geometry.slots > 0 && geometry.page_size > 0).then_some(geometry)
    }

    /// How many device slots this driver enables: its own cap, never more than the controller
    /// offers.
    pub fn max_slots(&self) -> usize {
        usize::from(self.slots).min(MAX_SLOTS)
    }

    /// The common buffer layout for this geometry.
    pub fn layout(&self) -> Layout {
        Layout::new(self)
    }
}

// --- The common buffer layout ------------------------------------------------------------------

/// Align a byte count up to 64 bytes: every region the controller reads is 64-byte aligned.
const fn align64(bytes: usize) -> usize {
    (bytes + 63) & !63
}

/// The common buffer's layout: where each of the controller's data structures sits, as byte
/// offsets within the buffer.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// The buffer's total size in bytes.
    pub bytes: usize,
    /// The device context base address array: `max_slots + 1` 64-bit entries (entry 0 the
    /// scratchpad array pointer).
    pub dcbaa: usize,
    /// The scratchpad buffer array (0 when the controller needs none).
    pub scratch_array: usize,
    /// The scratchpad buffers themselves (0 when none).
    pub scratch_buffers: usize,
    /// The command ring: [`CMD_ENTRIES`] usable TRBs plus the link TRB.
    pub command_ring: usize,
    /// The event ring: [`EVENT_ENTRIES`] TRBs.
    pub event_ring: usize,
    /// The event ring segment table: one 16-byte entry.
    pub erst: usize,
    /// The control-transfer staging buffer.
    pub staging: usize,
    /// Per slot index (0-based): the device context (32 entries).
    pub slot_device: [usize; MAX_SLOTS],
    /// Per slot index: the input context (33 entries: control, slot, 31 endpoints).
    pub slot_input: [usize; MAX_SLOTS],
    /// Per slot index: endpoint 0's transfer ring ([`EP0_ENTRIES`] usable TRBs plus the link).
    pub slot_ep0_ring: [usize; MAX_SLOTS],
    /// Per slot index, per extra endpoint ring (DCI - 2): the endpoint's transfer ring
    /// ([`EP_ENTRIES`] usable TRBs plus the link).
    pub slot_ep_rings: [[usize; EP_RINGS]; MAX_SLOTS],
}

impl Layout {
    /// The layout for `geom`'s geometry.
    fn new(geom: &Geometry) -> Self {
        fn region(at: &mut usize, bytes: usize) -> usize {
            let start = *at;
            *at = align64(*at + bytes);
            start
        }
        let slots = geom.max_slots();
        let ctx = geom.context_size;
        let mut at = 0usize;
        let dcbaa = region(&mut at, (slots + 1) * 8);
        let scratch_array = if geom.scratchpads > 0 {
            region(&mut at, usize::from(geom.scratchpads) * 8)
        } else {
            0
        };
        let scratch_buffers = if geom.scratchpads > 0 {
            // The scratchpad buffers are page-aligned.
            let page = geom.page_size as usize;
            at = (at + page - 1) & !(page - 1);
            region(&mut at, usize::from(geom.scratchpads) * page)
        } else {
            0
        };
        let command_ring = region(&mut at, (CMD_ENTRIES + 1) * ring::TRB_BYTES);
        let event_ring = region(&mut at, EVENT_ENTRIES * ring::TRB_BYTES);
        let erst = region(&mut at, 16);
        let staging = region(&mut at, STAGING_BYTES);
        let mut slot_device = [0usize; MAX_SLOTS];
        let mut slot_input = [0usize; MAX_SLOTS];
        let mut slot_ep0_ring = [0usize; MAX_SLOTS];
        let mut slot_ep_rings = [[0usize; EP_RINGS]; MAX_SLOTS];
        for slot in 0..slots {
            slot_device[slot] = region(&mut at, 32 * ctx);
            slot_input[slot] = region(&mut at, 33 * ctx);
            slot_ep0_ring[slot] = region(&mut at, (EP0_ENTRIES + 1) * ring::TRB_BYTES);
            for ring in 0..EP_RINGS {
                slot_ep_rings[slot][ring] = region(&mut at, (EP_ENTRIES + 1) * ring::TRB_BYTES);
            }
        }
        Layout {
            bytes: at,
            dcbaa,
            scratch_array,
            scratch_buffers,
            command_ring,
            event_ring,
            erst,
            staging,
            slot_device,
            slot_input,
            slot_ep0_ring,
            slot_ep_rings,
        }
    }
}

// --- The common buffer's byte access ------------------------------------------------------------

/// The common buffer size a geometry needs.
pub fn memory_bytes(geom: &Geometry) -> usize {
    geom.layout().bytes
}

/// Read the little-endian u32 at the byte offset `at`.
pub fn read_u32(mem: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([mem[at], mem[at + 1], mem[at + 2], mem[at + 3]])
}

/// Write the little-endian u32 at the byte offset `at`.
pub fn write_u32(mem: &mut [u8], at: usize, value: u32) {
    mem[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// Read `out.len()` bytes from the byte offset `at`.
pub fn read_bytes(mem: &[u8], at: usize, out: &mut [u8]) {
    out.copy_from_slice(&mem[at..at + out.len()]);
}

/// Write `bytes` at the byte offset `at`.
pub fn write_bytes(mem: &mut [u8], at: usize, bytes: &[u8]) {
    mem[at..at + bytes.len()].copy_from_slice(bytes);
}

// --- The port status translation ----------------------------------------------------------------

/// Translate a PORTSC value into the seam's port flags. The raw word a [`PortStatus`] keeps is
/// the low half of PORTSC (connect, enable, reset, link state, power, speed); the change bits
/// live in the high half and reach the seam as flags only.
pub fn port_status_flags(portsc: u32) -> u16 {
    let mut flags = 0u16;
    if portsc & PORTSC_CCS != 0 {
        flags |= PORT_CURRENT_CONNECT;
    }
    if portsc & PORTSC_CSC != 0 {
        flags |= PORT_CONNECT_CHANGE;
    }
    if portsc & PORTSC_PED != 0 {
        flags |= PORT_ENABLED;
    }
    if portsc & PORTSC_PEC != 0 {
        flags |= PORT_ENABLE_CHANGE;
    }
    if (portsc & PORTSC_SPEED_MASK) >> 10 == u32::from(SPEED_LOW) {
        flags |= PORT_LOW_SPEED;
    }
    if portsc & PORTSC_PR != 0 {
        flags |= PORT_RESET;
    }
    if (portsc & PORTSC_PLS_MASK) >> 5 == PLS_U3 {
        flags |= PORT_SUSPEND;
    }
    if portsc & PORTSC_PP != 0 {
        flags |= PORT_POWER;
    }
    flags
}

/// The seam's port status for a PORTSC value.
pub fn port_status(portsc: u32) -> PortStatus {
    PortStatus::new(port_status_flags(portsc), portsc as u16)
}

/// The change bits a PORTSC value shows, as the seam's change flags (for the interrupt entry's
/// changed-ports report).
pub fn port_change_flags(portsc: u32) -> u16 {
    port_status_flags(portsc) & PORT_CHANGE_BITS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A register file standing in for the BAR: a flat dword array indexed by byte offset.
    struct Regs {
        dwords: Vec<u32>,
    }

    impl Regs {
        fn new() -> Self {
            Regs {
                dwords: vec![0; 0x400],
            }
        }

        fn set(&mut self, offset: u32, value: u32) {
            self.dwords[(offset / 4) as usize] = value;
        }
    }

    impl Mmio for Regs {
        fn read32(&mut self, offset: u32) -> u32 {
            assert!(offset % 4 == 0, "unaligned register read at {offset:#x}");
            self.dwords[(offset / 4) as usize]
        }

        fn write32(&mut self, offset: u32, value: u32) {
            assert!(offset % 4 == 0, "unaligned register write at {offset:#x}");
            self.dwords[(offset / 4) as usize] = value;
        }
    }

    /// A controller with the documented typical configuration: CAPLENGTH 0x40, version 1.0, 8
    /// ports, 64 slots, 16
    /// interrupters, no scratchpads, 32-byte contexts, 64-bit addressing, xECP at 0x20,
    /// doorbells at 0x2000, runtime at 0x1000, 4 KiB pages.
    fn qemu_regs() -> Regs {
        let mut regs = Regs::new();
        regs.set(CAP_CAPLENGTH, 0x40 | (0x0100 << 16));
        regs.set(CAP_HCSPARAMS1, (8 << 24) | (16 << 8) | 64);
        regs.set(CAP_HCSPARAMS2, 0x0F);
        regs.set(CAP_HCCPARAMS1, 0x0008_0001);
        regs.set(CAP_DBOFF, 0x2000);
        regs.set(CAP_RTSOFF, 0x1000);
        regs.set(0x40 + OP_PAGESIZE, 1);
        regs
    }

    /// The geometry decodes each capability field at its position.
    #[test]
    fn the_geometry_decodes_the_capability_registers() {
        let mut regs = qemu_regs();
        let geom = Geometry::read(&mut regs).expect("a sane controller");
        assert_eq!(
            geom,
            Geometry {
                version: 0x0100,
                cap_length: 0x40,
                dboff: 0x2000,
                rtsoff: 0x1000,
                ports: 8,
                slots: 64,
                interrupters: 16,
                scratchpads: 0,
                context_size: 32,
                addr64: true,
                xecp: 0x20,
                page_size: 4096,
            }
        );
        assert_eq!(
            geom.max_slots(),
            MAX_SLOTS,
            "the driver's cap, not the hardware's 64"
        );
    }

    /// A controller with no ports, no slots or no page size is refused; the context-size flag
    /// selects 64-byte contexts and the scratchpad count decodes from both halves.
    #[test]
    fn a_nonsense_controller_is_refused_and_the_flags_decode() {
        let mut regs = qemu_regs();
        regs.set(CAP_HCSPARAMS1, (8 << 24) | (16 << 8) | 0);
        assert_eq!(Geometry::read(&mut regs), None, "no slots");

        let mut regs = qemu_regs();
        regs.set(CAP_HCSPARAMS1, (0 << 24) | (16 << 8) | 64);
        assert_eq!(Geometry::read(&mut regs), None, "no ports");

        let mut regs = qemu_regs();
        regs.set(0x40 + OP_PAGESIZE, 0);
        assert_eq!(Geometry::read(&mut regs), None, "no page size");

        // CAPLENGTH must be a usable dword-aligned offset: zero or unaligned values would make
        // every operational register read misaligned.
        let mut regs = qemu_regs();
        regs.set(CAP_CAPLENGTH, 0x0100_0000);
        assert_eq!(Geometry::read(&mut regs), None, "zero CAPLENGTH");
        let mut regs = qemu_regs();
        regs.set(CAP_CAPLENGTH, 0x0100_0042);
        assert_eq!(Geometry::read(&mut regs), None, "unaligned CAPLENGTH");

        // The reserved low bits of DBOFF and RTSOFF are masked off the offsets used later.
        let mut regs = qemu_regs();
        regs.set(CAP_DBOFF, 0x2003);
        regs.set(CAP_RTSOFF, 0x101F);
        let geom = Geometry::read(&mut regs).expect("sane");
        assert_eq!(geom.dboff, 0x2000);
        assert_eq!(geom.rtsoff, 0x1000);

        let mut regs = qemu_regs();
        regs.set(CAP_HCCPARAMS1, 0x0008_0004); // CSZ, no 64-bit addressing
                                               // Hi 21, Lo 31: a 703-buffer count, above what a
                                               // byte holds — a truncating decode
                                               // would report 191 here.
        regs.set(CAP_HCSPARAMS2, (0x1F << 27) | (0x15 << 21));
        let geom = Geometry::read(&mut regs).expect("sane");
        assert_eq!(geom.context_size, 64);
        assert_eq!(geom.scratchpads, 703);
        assert!(!geom.addr64);

        // The count's full 10-bit range decodes: Hi 31, Lo 31 is the maximum, 1023.
        let mut regs = qemu_regs();
        regs.set(CAP_HCSPARAMS2, (0x1F << 27) | (0x1F << 21));
        let geom = Geometry::read(&mut regs).expect("sane");
        assert_eq!(geom.scratchpads, 1023);
    }

    /// The layout gives every region its 64-byte-aligned offset, sizes the rings and contexts
    /// from the geometry, and totals the buffer.
    #[test]
    fn the_layout_places_every_region_aligned() {
        let mut regs = qemu_regs();
        let geom = Geometry::read(&mut regs).expect("sane");
        let layout = geom.layout();
        assert_eq!(layout.dcbaa, 0);
        assert_eq!(layout.scratch_array, 0, "no scratchpads");
        assert_eq!(layout.scratch_buffers, 0);
        // Every region starts 64-byte aligned and the regions do not overlap.
        let mut regions = [
            layout.dcbaa,
            layout.command_ring,
            layout.event_ring,
            layout.erst,
            layout.staging,
            layout.slot_device[0],
            layout.slot_input[0],
            layout.slot_ep0_ring[0],
            layout.slot_ep_rings[0][0],
            layout.slot_ep_rings[0][EP_RINGS - 1],
        ];
        regions.sort_unstable();
        for window in regions.windows(2) {
            assert_eq!(window[0] % 64, 0, "aligned");
            assert!(window[0] < window[1], "distinct, ordered");
        }
        // The DCBAA holds max_slots + 1 entries; the command ring its TRBs plus the link.
        assert_eq!(
            layout.command_ring - layout.dcbaa >= (MAX_SLOTS + 1) * 8,
            true
        );
        assert_eq!(
            layout.event_ring - layout.command_ring,
            align64((CMD_ENTRIES + 1) * ring::TRB_BYTES)
        );
        assert_eq!(
            layout.erst - layout.event_ring,
            align64(EVENT_ENTRIES * ring::TRB_BYTES)
        );
        assert_eq!(layout.staging - layout.erst, align64(16));
        // Per-slot regions repeat for every enabled slot, and the buffer covers them all.
        assert_ne!(layout.slot_device[1], 0);
        assert_ne!(layout.slot_ep0_ring[MAX_SLOTS - 1], 0);
        assert_ne!(layout.slot_ep_rings[MAX_SLOTS - 1][EP_RINGS - 1], 0);
        assert!(layout.bytes > layout.slot_ep_rings[MAX_SLOTS - 1][EP_RINGS - 1]);
        assert_eq!(layout.bytes % 64, 0);
        // 64-byte contexts double the context regions.
        let mut regs = qemu_regs();
        regs.set(CAP_HCCPARAMS1, 0x0008_0005);
        let wide = Geometry::read(&mut regs).expect("sane").layout();
        assert_eq!(wide.slot_input[0] - wide.slot_device[0], align64(32 * 64));
    }

    /// A controller needing scratchpads gets their array and page-aligned buffers in the
    /// layout, sized by the full 10-bit count.
    #[test]
    fn scratchpads_take_their_regions() {
        let mut regs = qemu_regs();
        regs.set(CAP_HCSPARAMS2, 2 << 27); // two scratchpad buffers
        let geom = Geometry::read(&mut regs).expect("sane");
        assert_eq!(geom.scratchpads, 2);
        let layout = geom.layout();
        assert_eq!(layout.scratch_array, align64((MAX_SLOTS + 1) * 8));
        assert_eq!(
            layout.scratch_buffers % geom.page_size as usize,
            0,
            "page-aligned"
        );
        assert!(layout.scratch_buffers > layout.scratch_array);
        assert_eq!(
            layout.command_ring - layout.scratch_buffers,
            align64(2 * geom.page_size as usize)
        );

        // A count above 255 sizes the regions by the whole value, not a truncated byte.
        let mut regs = qemu_regs();
        regs.set(CAP_HCSPARAMS2, (0x1F << 27) | (0x15 << 21)); // 703 buffers
        let geom = Geometry::read(&mut regs).expect("sane");
        assert_eq!(geom.scratchpads, 703);
        let layout = geom.layout();
        assert_eq!(
            layout.command_ring - layout.scratch_buffers,
            align64(703 * geom.page_size as usize)
        );
    }

    /// The byte helpers round-trip little-endian at their offsets.
    #[test]
    fn the_byte_helpers_round_trip() {
        let mut mem = [0u8; 32];
        write_u32(&mut mem, 4, 0xDEAD_BEEF);
        assert_eq!(read_u32(&mem, 4), 0xDEAD_BEEF);
        assert_eq!(&mem[4..8], &[0xEF, 0xBE, 0xAD, 0xDE]);
        write_bytes(&mut mem, 8, &[1, 2, 3, 4]);
        let mut out = [0u8; 4];
        read_bytes(&mem, 8, &mut out);
        assert_eq!(out, [1, 2, 3, 4]);
    }

    /// The port status translation maps each PORTSC bit to its seam flag, keeps the speed and
    /// link-state fields decoded, and leaves the raw word the low half.
    #[test]
    fn the_port_status_translates_portsc_into_the_seam_flags() {
        let all = PORTSC_CCS
            | PORTSC_PED
            | PORTSC_PR
            | PORTSC_PP
            | PORTSC_CSC
            | PORTSC_PEC
            | (SPEED_LOW as u32) << 10
            | (PLS_U3 << 5);
        let status = port_status(all);
        assert!(status.connected());
        assert!(status.enabled());
        assert!(status.resetting());
        assert!(status.powered());
        assert!(status.connect_change());
        assert!(status.enable_change());
        assert!(status.low_speed());
        assert!(status.suspended());
        assert_eq!(status.raw(), all as u16, "the low half as read");
        assert_eq!(port_change_flags(all), PORT_CHANGE_BITS);

        let empty = port_status(PORTSC_PP);
        assert!(!empty.connected() && !empty.enabled() && !empty.low_speed());
        assert!(empty.powered());
        assert_eq!(port_change_flags(PORTSC_PP), 0);
        // A high-speed port is not low speed; U0 is not suspended.
        let high =
            port_status(PORTSC_CCS | PORTSC_PED | ((SPEED_HIGH as u32) << 10) | (PLS_U0 << 5));
        assert!(!high.low_speed());
        assert!(!high.suspended());
    }

    /// The class code is the PCI serial-bus USB xHCI programming interface.
    #[test]
    fn the_probe_claims_the_xhci_class_code_only() {
        assert!(is_host_controller(CLASS_XHCI));
        assert_eq!(CLASS_XHCI, 0x0C_03_30);
        assert!(!is_host_controller(0x0C_03_00), "UHCI is its own driver");
        assert!(!is_host_controller(0x0C_03_20), "EHCI is not this driver");
        assert!(!is_host_controller(0x0C_00_00));
    }

    /// The DCI masks the endpoint number to its low four bits: the reserved bits 6:4 of a
    /// device-supplied bEndpointAddress cannot inflate the context index.
    #[test]
    fn the_dci_masks_the_endpoint_number() {
        assert_eq!(dci_of(0x00), 1, "endpoint 0 is DCI 1");
        assert_eq!(dci_of(0x80), 1, "endpoint 0 IN is DCI 1 too");
        assert_eq!(dci_of(0x01), 2);
        assert_eq!(dci_of(0x81), 3);
        assert_eq!(dci_of(0x02), 4);
        assert_eq!(dci_of(0x82), 5);
        assert_eq!(dci_of(0x41), 2, "the reserved bits 6:4 are masked off");
        assert_eq!(dci_of(0xC1), 3, "bit 7 stays the direction bit");
    }
}
