//! The xHCI driver's controller: the register machine over [`Mmio`], the common buffer's
//! layout, the bring-up sequence, and the root-hub port operations.
//!
//! [`Xhci`] is generic over its register access, so the host tests run it against the simulated
//! controller ([`super::sim`]) and the target against the mapped BAR. The controller's data
//! structures live in one common buffer whose layout ([`Layout`]) the geometry determines; the
//! buffer's bus address and slice are attached at construction. Bring-up halts and resets the
//! controller, zeroes the buffer only then (no stale cycle bits anywhere the controller reads,
//! and no firmware or in-flight DMA writing into the just-cleared rings), programmes the slot
//! count, the DCBAA, the command ring and the event ring, and sets the run bit. The
//! port operations translate PORTSC into the seam's port status and drive power, reset and
//! enable with the semantics the hardware applies: a reset write resets the port, the
//! controller enables a connected port when the reset completes, and writing the enable bit
//! disables it.

use super::ring::{EventRing, Ring};
use super::sniff::SniffedEndpoint;
use super::{
    port_status,
    Geometry,
    Layout,
    Mmio,
    CMD_ENTRIES,
    CMD_HCRST,
    CMD_RUN,
    CRCR_RCS,
    EP0_ENTRIES,
    EP_ENTRIES,
    EP_RINGS,
    EVENT_ENTRIES,
    HALT_WAIT_US,
    MAX_SLOTS,
    MAX_SNIFFED,
    OP_CONFIG,
    OP_CRCR,
    OP_DCBAAP,
    OP_USBCMD,
    OP_USBSTS,
    POLL_US,
    PORTSC_CHANGE,
    PORTSC_PED,
    PORTSC_PP,
    PORTSC_PR,
    PORTSC_PRESERVE,
    PORT_POWER_DELAY_US,
    PORT_RESET_WAIT_US,
    RESET_WAIT_US,
    RUN_ERDP,
    RUN_ERSTBA,
    RUN_ERSTSZ,
    STS_HCH,
};
use crate::hw::usb::{Completion, PortStatus, Step};

/// What a control transfer's SETUP packet asks the driver to sniff out of its data stage as the
/// answer passes through the staging buffer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sniff {
    /// Nothing.
    None,
    /// A GET_DESCRIPTOR(device) answer: bMaxPacketSize0.
    DeviceDescriptor,
    /// A GET_DESCRIPTOR(configuration) answer: the endpoint descriptors.
    ConfigDescriptor,
}

/// One extra endpoint's state, by ring slot (its DCI - 2; endpoint 0 has its own ring).
#[derive(Clone, Copy)]
pub(crate) struct Endpoint {
    /// The USB endpoint address this ring serves (0: not configured).
    pub(crate) address: u8,
    /// The endpoint's transfer type (2 bulk, 3 interrupt), for its endpoint context.
    pub(crate) kind: u8,
    /// The maximum packet size, from the endpoint descriptor.
    pub(crate) max_packet: u16,
    /// The endpoint's transfer ring producer.
    pub(crate) ring: Ring,
    /// The endpoint's controller-side state is unknown (a recovery command failed). Brick as
    /// designed: the endpoint refuses transfers from then on rather than reusing a ring the
    /// controller may still target — fail-safe, since a wrong reuse would corrupt transfers
    /// silently. Nothing re-configures a stale endpoint yet (that re-initialization is later
    /// work); the device is recoverable by re-enumeration once hot-plug re-enumeration exists.
    pub(crate) stale: bool,
    /// The host-side data toggle may be out of step with the device's (a transfer was cancelled
    /// mid-flight): the next toggle reset re-configures the endpoint to force DATA0.
    pub(crate) toggle_unknown: bool,
}

impl Endpoint {
    pub(crate) const fn new() -> Self {
        Endpoint {
            address: 0,
            kind: 0,
            max_packet: 0,
            ring: Ring::new(0, EP_ENTRIES),
            stale: false,
            toggle_unknown: false,
        }
    }
}

/// One device slot's state. Slot ids come from the controller; the driver's regions are indexed
/// by slot id - 1, so a slot id past [`MAX_SLOTS`] is refused.
#[derive(Clone, Copy)]
pub(crate) struct Slot {
    /// The slot id (0: free).
    pub(crate) id: u8,
    /// The root-hub port the device sits on.
    pub(crate) port: u8,
    /// The port's speed id.
    pub(crate) speed: u8,
    /// The USB address the controller assigned (read back from the output slot context; 0
    /// while the set-address request is blocked).
    pub(crate) wire_address: u8,
    /// The address the enumeration path assigned (the SET_ADDRESS request's value).
    pub(crate) enum_address: u8,
    /// Endpoint 0's maximum packet size, learned from the device descriptor.
    pub(crate) max_packet0: u16,
    /// Endpoint 0's transfer ring producer.
    pub(crate) ep0: Ring,
    /// The endpoint's controller-side state is unknown (a recovery command failed): the slot
    /// refuses transfers from then on — brick as designed, fail-safe (see [`Endpoint::stale`]);
    /// re-initializing the endpoint is later work.
    pub(crate) ep0_stale: bool,
    /// The extra endpoints (DCI 2 through EP_RINGS + 1), by ring slot (DCI - 2).
    pub(crate) eps: [Endpoint; EP_RINGS],
    /// The endpoint descriptors sniffed out of the configuration-descriptor data stages, waiting
    /// for their first transfer to configure them.
    pub(crate) sniffed: [SniffedEndpoint; MAX_SNIFFED],
    /// How many of [`Slot::sniffed`] are filled.
    pub(crate) sniffed_count: usize,
    /// The configuration value the enumeration path set, for the configure-endpoint commands.
    pub(crate) config_value: u8,
}

impl Slot {
    pub(crate) const fn new() -> Self {
        Slot {
            id: 0,
            port: 0,
            speed: 0,
            wire_address: 0,
            enum_address: 0,
            max_packet0: 8,
            ep0: Ring::new(0, EP0_ENTRIES),
            ep0_stale: false,
            eps: [Endpoint::new(); EP_RINGS],
            sniffed: [SniffedEndpoint {
                address: 0,
                kind: 0,
                max_packet: 0,
            }; MAX_SNIFFED],
            sniffed_count: 0,
            config_value: 0,
        }
    }
}

/// The outstanding transfer, if any.
pub(crate) struct Pending {
    /// The slot index (0-based) the transfer runs on.
    pub(crate) slot: usize,
    /// The address and endpoint the URB named.
    pub(crate) address: u8,
    pub(crate) endpoint: u8,
    /// The endpoint's DCI (1 for endpoint 0, 2n / 2n+1 for endpoint n OUT / IN).
    pub(crate) dci: u8,
    /// The data stage's length and direction.
    pub(crate) data_len: u32,
    pub(crate) data_in: bool,
    /// The SETUP packet (kept for the descriptor sniff; zero for a bulk transfer).
    pub(crate) setup: [u8; 8],
    /// The bus addresses of the TD's TRBs (data_bus 0 when there is no data stage; setup_bus and
    /// status_bus 0 for a bulk transfer, whose single normal TRB is data_bus).
    pub(crate) setup_bus: u64,
    pub(crate) data_bus: u64,
    pub(crate) status_bus: u64,
    /// How many TRBs the TD occupies (retired from the ring on completion).
    pub(crate) trb_count: usize,
    /// The residual a short-packet event on the data TRB reported.
    pub(crate) short: Option<u32>,
    /// What the transfer's data stage is sniffed for.
    pub(crate) sniff: Sniff,
    /// A completion reported without any ring traffic (the intercepted SET_ADDRESS).
    pub(crate) synthetic: Option<Completion>,
}

/// A command completion event, stashed by the event pump for the command wait.
#[derive(Clone, Copy)]
pub(crate) struct CommandResult {
    /// The command TRB's bus address.
    pub(crate) ptr: u64,
    /// The completion code.
    pub(crate) code: u8,
    /// The slot id the event carries.
    pub(crate) slot_id: u8,
}

/// One xHCI controller: the register machine, the common buffer, the rings and the slots.
pub struct Xhci<'a, M> {
    pub(crate) mmio: M,
    pub(crate) geom: Geometry,
    pub(crate) layout: Layout,
    /// The common buffer's bus base address.
    pub(crate) mem_bus: u64,
    /// The common buffer (None until attached).
    pub(crate) mem: Option<&'a mut [u8]>,
    /// The command ring producer.
    pub(crate) cmd: Ring,
    /// The event ring consumer.
    pub(crate) event: EventRing,
    /// The device slots, indexed by slot id - 1.
    pub(crate) slots: [Slot; MAX_SLOTS],
    /// The root-hub port whose reset most recently completed: the port an address-0 transfer
    /// binds to.
    pub(crate) pending_port: Option<u8>,
    /// The outstanding transfer.
    pub(crate) pending: Option<Pending>,
    /// The latest command completion event.
    pub(crate) command_result: Option<CommandResult>,
    /// Bit `port - 1` set for every port whose change event was seen.
    pub(crate) changed_ports: u32,
    /// A command timed out and was aborted: the controller refuses transfers until reset.
    pub(crate) faulted: bool,
}

impl<'a, M: Mmio> Xhci<'a, M> {
    /// Read the controller's geometry from its capability registers.
    pub fn read_geometry(mmio: &mut M) -> Option<Geometry> {
        Geometry::read(mmio)
    }

    /// A controller over `mmio` with the common buffer at the bus address `mem_bus`, its memory
    /// `mem`. None when the buffer is too small for the geometry's layout or lies above 4 GiB
    /// on a controller without 64-bit addressing.
    pub fn new(mmio: M, geom: Geometry, mem_bus: u64, mem: &'a mut [u8]) -> Option<Self> {
        let layout = geom.layout();
        if mem.len() < layout.bytes {
            return None;
        }
        if !geom.addr64 && mem_bus + layout.bytes as u64 > u64::from(u32::MAX) {
            return None;
        }
        Some(Xhci {
            cmd: Ring::new(mem_bus + layout.command_ring as u64, CMD_ENTRIES),
            event: EventRing::new(mem_bus + layout.event_ring as u64, EVENT_ENTRIES),
            mmio,
            geom,
            layout,
            mem_bus,
            mem: Some(mem),
            slots: [Slot::new(); MAX_SLOTS],
            pending_port: None,
            pending: None,
            command_result: None,
            changed_ports: 0,
            faulted: false,
        })
    }

    /// The byte offset of the bus address `bus` within the common buffer.
    pub(crate) fn off(&self, bus: u64) -> usize {
        bus.wrapping_sub(self.mem_bus) as usize
    }

    /// The bus address of the buffer offset `at`.
    pub(crate) fn bus(&self, at: usize) -> u64 {
        self.mem_bus + at as u64
    }

    /// The common buffer.
    pub(crate) fn mem(&mut self) -> &mut [u8] {
        self.mem
            .as_deref_mut()
            .expect("the common buffer is attached")
    }

    /// Read an operational register.
    pub(crate) fn op_read(&mut self, reg: u32) -> u32 {
        self.mmio.read32(self.geom.cap_length + reg)
    }

    /// Write an operational register.
    pub(crate) fn op_write(&mut self, reg: u32, value: u32) {
        self.mmio.write32(self.geom.cap_length + reg, value);
    }

    /// Write a 64-bit operational register, low dword first.
    pub(crate) fn op_write64(&mut self, reg: u32, value: u64) {
        self.op_write(reg, value as u32);
        self.op_write(reg + 4, (value >> 32) as u32);
    }

    /// Write a runtime register.
    pub(crate) fn run_write(&mut self, reg: u32, value: u32) {
        self.mmio.write32(self.geom.rtsoff + reg, value);
    }

    /// Write a 64-bit runtime register, low dword first.
    pub(crate) fn run_write64(&mut self, reg: u32, value: u64) {
        self.run_write(reg, value as u32);
        self.run_write(reg + 4, (value >> 32) as u32);
    }

    /// Ring a doorbell: `index` is the slot id (0 the command ring), `value` the target and
    /// stream id.
    pub(crate) fn db_write(&mut self, index: u32, value: u32) {
        self.mmio.write32(self.geom.dboff + 4 * index, value);
    }

    /// Read a root-hub port's PORTSC.
    pub(crate) fn portsc_read(&mut self, port: u8) -> u32 {
        self.op_read(super::portsc_offset(port))
    }

    /// Write a root-hub port's PORTSC.
    pub(crate) fn portsc_write(&mut self, port: u8, value: u32) {
        self.op_write(super::portsc_offset(port), value);
    }

    /// Whether the controller is running (the halt bit clear).
    pub(crate) fn running(&mut self) -> bool {
        self.op_read(OP_USBSTS) & STS_HCH == 0
    }

    /// The slot index for a slot id, when the driver has a region for it.
    pub(crate) fn slot_index(&self, slot_id: u8) -> Option<usize> {
        (slot_id > 0 && usize::from(slot_id) <= self.geom.max_slots())
            .then_some(usize::from(slot_id) - 1)
    }

    /// The bus address of a slot's device context.
    pub(crate) fn slot_device_bus(&self, index: usize) -> u64 {
        self.bus(self.layout.slot_device[index])
    }

    /// The bus address of a slot's input context.
    pub(crate) fn slot_input_bus(&self, index: usize) -> u64 {
        self.bus(self.layout.slot_input[index])
    }

    /// The bus address of a slot's endpoint 0 ring.
    pub(crate) fn slot_ep0_bus(&self, index: usize) -> u64 {
        self.bus(self.layout.slot_ep0_ring[index])
    }

    /// The bus address of a slot's extra endpoint ring (`ring` is the ring slot, DCI - 2).
    pub(crate) fn slot_ep_bus(&self, index: usize, ring: usize) -> u64 {
        self.bus(self.layout.slot_ep_rings[index][ring])
    }

    /// The staging buffer's bus address.
    pub(crate) fn staging_bus(&self) -> u64 {
        self.bus(self.layout.staging)
    }
}

impl<M: Mmio + super::Delay> Xhci<'_, M> {
    /// Halt the controller: clear the run bit and wait for the halt bit. False when it never
    /// halts.
    pub(crate) fn halt(&mut self) -> bool {
        let cmd = self.op_read(OP_USBCMD);
        if cmd & CMD_RUN != 0 {
            self.op_write(OP_USBCMD, cmd & !CMD_RUN);
        }
        let mut waited = 0;
        while self.op_read(OP_USBSTS) & STS_HCH == 0 {
            if waited >= HALT_WAIT_US {
                return false;
            }
            self.mmio.delay_us(POLL_US);
            waited += POLL_US;
        }
        true
    }

    /// The host controller reset: write the reset bit and wait for the controller to clear it.
    /// The rings, slots and outstanding transfer are forgotten with the controller's state.
    /// False when the reset never completes.
    pub fn reset(&mut self) -> bool {
        self.op_write(OP_USBCMD, CMD_HCRST);
        let mut waited = 0;
        loop {
            if self.op_read(OP_USBCMD) & CMD_HCRST == 0 {
                break;
            }
            if waited >= RESET_WAIT_US {
                return false;
            }
            self.mmio.delay_us(POLL_US);
            waited += POLL_US;
        }
        {
            let layout = self.layout;
            let cmd = &mut self.cmd;
            let mem = self
                .mem
                .as_deref_mut()
                .expect("the common buffer is attached");
            cmd.reset(mem, layout.command_ring);
        }
        self.event.reset();
        self.slots = [Slot::new(); MAX_SLOTS];
        self.pending = None;
        self.command_result = None;
        self.faulted = false;
        true
    }

    /// Bring the controller from "claimed" up to running: report the capability registers, halt,
    /// reset, programme the slot count, the DCBAA (with the scratchpad array when the controller
    /// needs one), the command ring and the event ring, and set the run bit. False when the
    /// controller never halts, never resets, or does not run.
    pub fn bring_up(&mut self, report: &mut dyn FnMut(Step)) -> bool {
        if self.mem.is_none() {
            return false;
        }
        let command = self.op_read(OP_USBCMD);
        let status = self.op_read(OP_USBSTS);
        report(Step::Capabilities {
            command: command as u16,
            status: status as u16,
        });
        if !self.halt() {
            return false;
        }
        report(Step::Halted);
        let completed = self.reset();
        report(Step::HostReset { completed });
        if !completed {
            return false;
        }
        // Zero the whole buffer only now: the controller is halted and reset, so no firmware
        // or in-flight DMA can write into it behind the zeroing (zeroing first would let a
        // still-running controller DMA stale events and contexts into the just-cleared rings).
        self.mem().fill(0);
        // The enabled slot count, then the DCBAA.
        self.op_write(OP_CONFIG, self.geom.max_slots() as u32);
        self.op_write64(OP_DCBAAP, self.bus(self.layout.dcbaa));
        if self.geom.scratchpads > 0 {
            // DCBAA entry 0 points at the scratchpad buffer array, each entry a page.
            let array_bus = self.bus(self.layout.scratch_array);
            let buffers_bus = self.bus(self.layout.scratch_buffers);
            let count = usize::from(self.geom.scratchpads);
            let page = self.geom.page_size as usize;
            let dcbaa = self.layout.dcbaa;
            let scratch_array = self.layout.scratch_array;
            let mem = self.mem();
            for i in 0..count {
                let buffer = buffers_bus + (i * page) as u64;
                super::write_u32(mem, scratch_array + 8 * i, buffer as u32);
                super::write_u32(mem, scratch_array + 8 * i + 4, (buffer >> 32) as u32);
            }
            super::write_u32(mem, dcbaa, array_bus as u32);
            super::write_u32(mem, dcbaa + 4, (array_bus >> 32) as u32);
        }
        // The command ring: fresh producer state with its link TRB, then CRCR.
        {
            let layout = self.layout;
            let cmd = &mut self.cmd;
            let mem = self
                .mem
                .as_deref_mut()
                .expect("the common buffer is attached");
            cmd.reset(mem, layout.command_ring);
        }
        self.op_write64(OP_CRCR, self.cmd.base() | u64::from(CRCR_RCS));
        // The event ring: one segment table entry, then the runtime registers.
        {
            let base = self.bus(self.layout.event_ring);
            let erst = self.layout.erst;
            let mem = self.mem();
            super::write_u32(mem, erst, base as u32);
            super::write_u32(mem, erst + 4, (base >> 32) as u32);
            super::write_u32(mem, erst + 8, EVENT_ENTRIES as u32);
            super::write_u32(mem, erst + 12, 0);
        }
        self.run_write(RUN_ERSTSZ, 1);
        self.run_write64(RUN_ERDP, self.bus(self.layout.event_ring));
        self.run_write64(RUN_ERSTBA, self.bus(self.layout.erst));
        self.event.reset();
        // Run.
        let cmd = self.op_read(OP_USBCMD);
        self.op_write(OP_USBCMD, cmd | CMD_RUN);
        self.running()
    }

    /// How many root-hub ports the controller carries.
    pub fn port_count(&self) -> u8 {
        self.geom.ports
    }

    /// Read one root-hub port's status, translated into the seam's flags.
    pub fn port_status(&mut self, port: u8) -> PortStatus {
        port_status(self.portsc_read(port))
    }

    /// Power one root-hub port on or off, waiting for the port to settle after power-on.
    pub fn port_power(&mut self, port: u8, on: bool) {
        let portsc = self.portsc_read(port);
        let value = (portsc & PORTSC_PRESERVE) | if on { PORTSC_PP } else { 0 };
        self.portsc_write(port, value);
        if on {
            self.mmio.delay_us(PORT_POWER_DELAY_US);
        }
    }

    /// Reset one root-hub port: write the reset bit and wait for the controller to clear it
    /// (the reset completes synchronously on some controllers, and an empty port never raises
    /// it at all), then acknowledge the change bits the reset latched. False when the reset bit
    /// never clears.
    pub fn port_reset(&mut self, port: u8) -> bool {
        let portsc = self.portsc_read(port);
        self.portsc_write(port, (portsc & PORTSC_PRESERVE) | PORTSC_PR);
        let mut waited = 0;
        loop {
            let portsc = self.portsc_read(port);
            if portsc & PORTSC_PR == 0 {
                let change = portsc & PORTSC_CHANGE;
                if change != 0 {
                    self.portsc_write(port, (portsc & PORTSC_PRESERVE) | change);
                }
                return true;
            }
            if waited >= PORT_RESET_WAIT_US {
                return false;
            }
            self.mmio.delay_us(POLL_US);
            waited += POLL_US;
        }
    }

    /// Enable or disable one root-hub port. Enabling is the controller's own doing — it sets
    /// the enable bit when a connected port's reset completes — so enabling writes nothing.
    /// Disabling writes the enable bit, which disables the port.
    pub fn port_enable(&mut self, port: u8, on: bool) {
        if on {
            return;
        }
        let portsc = self.portsc_read(port);
        self.portsc_write(port, (portsc & PORTSC_PRESERVE) | PORTSC_PED);
    }

    /// Note a root-hub port's reset: the port an address-0 transfer binds to.
    pub(crate) fn note_port_reset(&mut self, port: u8) {
        self.pending_port = Some(port);
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::super::sim::{Sim, CAP_LENGTH, RTSOFF};
    use super::super::{OP_CRCR, OP_DCBAAP, RUN_ERSTBA, RUN_ERSTSZ, SPEED_FULL};
    use super::*;
    use crate::hw::usb::HostController;

    const BUS: u64 = 0x0050_0000;

    /// A controller over a sim with its common buffer attached (leaked, like the target's).
    /// All sim access goes through the controller's register access while it holds the sim.
    fn rig(sim: &mut Sim) -> Xhci<'static, &mut Sim> {
        let geom = sim.geometry();
        let bytes = super::super::memory_bytes(&geom);
        let mut buf = vec![0u8; bytes].into_boxed_slice();
        sim.attach_memory(buf.as_mut_ptr(), BUS, buf.len());
        let mem: &'static mut [u8] = Box::leak(buf);
        Xhci::new(sim, geom, BUS, mem).expect("the buffer fits the layout")
    }

    /// Bring-up reports the capability registers, the halt and the reset, programmes the slot
    /// count, the DCBAA, the command ring and the event ring in order, and leaves the
    /// controller running with a zeroed buffer.
    #[test]
    fn bring_up_programmes_everything_and_runs() {
        let mut sim = Sim::new();
        // The firmware left the controller running, with in-flight DMA that lands the moment
        // the driver halts it: the buffer zeroing must come after the halt and reset, or the
        // canary would survive into the rings the driver programmes.
        sim.set_reg(CAP_LENGTH + OP_USBCMD, CMD_RUN);
        sim.set_firmware_dma(true);
        let mut xhci = rig(&mut sim);
        let mut steps = Vec::new();
        assert!(HostController::bring_up(&mut xhci, &mut |step| steps.push(step)));
        assert_eq!(
            steps,
            [
                Step::Capabilities {
                    command: CMD_RUN as u16,
                    status: STS_HCH as u16,
                },
                Step::Halted,
                Step::HostReset { completed: true },
            ]
        );
        let layout = xhci.layout;
        assert!(xhci.mmio.running(), "the run bit is set");
        // The programmed registers.
        assert_eq!(xhci.mmio.reg(CAP_LENGTH + OP_CONFIG), MAX_SLOTS as u32);
        assert_eq!(
            u64::from(xhci.mmio.reg(CAP_LENGTH + OP_DCBAAP))
                | (u64::from(xhci.mmio.reg(CAP_LENGTH + OP_DCBAAP + 4)) << 32),
            BUS + layout.dcbaa as u64
        );
        let crcr = u64::from(xhci.mmio.reg(CAP_LENGTH + OP_CRCR))
            | (u64::from(xhci.mmio.reg(CAP_LENGTH + OP_CRCR + 4)) << 32);
        assert_eq!(crcr & !0x3F, BUS + layout.command_ring as u64);
        assert_eq!(crcr & 1, 1, "the ring cycle state");
        assert_eq!(xhci.mmio.reg(RTSOFF + RUN_ERSTSZ), 1);
        let erstba = u64::from(xhci.mmio.reg(RTSOFF + RUN_ERSTBA))
            | (u64::from(xhci.mmio.reg(RTSOFF + RUN_ERSTBA + 4)) << 32);
        assert_eq!(erstba, BUS + layout.erst as u64);
        // The command ring's link TRB points back at its base; the segment table names the
        // event ring.
        let mem = xhci.mem();
        let link = super::super::ring::read_trb(mem, layout.command_ring + CMD_ENTRIES * 16);
        assert_eq!(link.parameter(), BUS + layout.command_ring as u64);
        assert_eq!(link.trb_type(), super::super::trb::TYPE_LINK);
        assert_eq!(
            super::super::read_u32(mem, layout.erst),
            (BUS + layout.event_ring as u64) as u32
        );
        assert_eq!(
            super::super::read_u32(mem, layout.erst + 8),
            EVENT_ENTRIES as u32
        );
        // The firmware's canary was wiped by the zeroing that follows the halt and reset:
        // everything the driver did not programme is zero.
        for index in 0..EVENT_ENTRIES {
            assert_eq!(
                super::super::read_u32(mem, layout.event_ring + index * 16),
                0,
                "event ring TRB {index} carries the firmware canary"
            );
        }
        for index in 0..=MAX_SLOTS {
            assert_eq!(
                super::super::read_u32(mem, layout.dcbaa + index * 8),
                0,
                "DCBAA entry {index} carries the firmware canary"
            );
        }
        for index in 0..CMD_ENTRIES {
            assert_eq!(
                super::super::read_u32(mem, layout.command_ring + index * 16),
                0,
                "command ring TRB {index} carries the firmware canary"
            );
        }
    }

    /// A controller built without memory refuses to bring up.
    #[test]
    fn no_memory_no_bring_up() {
        let mut sim = Sim::new();
        let geom = sim.geometry();
        let mut buf = [0u8; 64];
        assert!(
            Xhci::new(&mut sim, geom, BUS, &mut buf).is_none(),
            "too small"
        );
    }

    /// A reset that never completes fails the bring-up at the reset step.
    #[test]
    fn a_stuck_reset_fails_the_bring_up() {
        let mut sim = Sim::new();
        sim.set_stuck_reset(true);
        let mut xhci = rig(&mut sim);
        let mut steps = Vec::new();
        assert!(!HostController::bring_up(&mut xhci, &mut |step| steps.push(step)));
        assert_eq!(
            steps,
            [
                Step::Capabilities {
                    command: 0,
                    status: STS_HCH as u16,
                },
                Step::Halted,
                Step::HostReset { completed: false },
            ]
        );
        assert!(!xhci.mmio.running());
    }

    /// The port operations: power writes the power bit and waits, status translates PORTSC,
    /// reset writes the reset bit and acknowledges the change bits a connected port latches,
    /// and disable writes the enable bit.
    #[test]
    fn the_port_operations_drive_portsc() {
        let mut sim = Sim::new();
        sim.plug(1, SPEED_FULL);
        let mut xhci = rig(&mut sim);
        assert!(HostController::bring_up(&mut xhci, &mut |_| {}));
        assert_eq!(xhci.port_count(), 8);

        // Power on: the power bit set, 20 ms waited.
        let before = xhci.mmio.now_us();
        xhci.port_power(1, true);
        assert_ne!(xhci.mmio.portsc(1) & PORTSC_PP, 0);
        assert_eq!(xhci.mmio.now_us() - before, u64::from(PORT_POWER_DELAY_US));

        // Status: connected, powered, with the connect change the plug latched.
        let status = xhci.port_status(1);
        assert!(status.connected());
        assert!(status.powered());
        assert!(status.connect_change());
        assert!(!status.enabled());

        // Reset: the connected port enables synchronously, the change bits acknowledged.
        assert!(xhci.port_reset(1));
        let status = xhci.port_status(1);
        assert!(status.enabled(), "the reset enabled the port");
        assert!(
            !status.connect_change(),
            "the change bits were acknowledged"
        );
        assert!(!status.low_speed());

        // An empty port resets to nothing and never enables.
        assert!(xhci.port_reset(2));
        assert!(!xhci.port_status(2).enabled());

        // Disable writes the enable bit (which disables the port on hardware that honours it).
        xhci.port_enable(1, false);
        let wrote = xhci.mmio.writes.iter().any(|&(offset, value)| {
            offset == CAP_LENGTH + super::super::portsc_offset(1) && value & PORTSC_PED != 0
        });
        assert!(wrote, "the disable wrote the enable bit");
        // Enable writes nothing.
        let writes = xhci.mmio.writes.len();
        xhci.port_enable(1, true);
        assert_eq!(xhci.mmio.writes.len(), writes);
    }

    /// The trait's reset forgets the rings and slots and leaves the controller halted.
    #[test]
    fn the_trait_reset_forgets_the_controller_state() {
        let mut sim = Sim::new();
        let mut xhci = rig(&mut sim);
        assert!(HostController::bring_up(&mut xhci, &mut |_| {}));
        assert!(xhci.mmio.running());
        assert!(HostController::reset(&mut xhci));
        assert!(!xhci.mmio.running(), "the reset halts the controller");
        assert!(xhci.slots.iter().all(|slot| slot.id == 0));
        assert!(xhci.pending.is_none());
    }
}
