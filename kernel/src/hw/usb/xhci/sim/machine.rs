//! The simulated controller's machine: the command ring consumer that answers enable-slot,
//! address-device, stop-endpoint and set-dequeue commands, the endpoint ring consumer that runs
//! control transfers against the queued device responses, and the event ring producer that
//! writes completion events back — all with the semantics the hardware applies (cycle-bit ring
//! walking with link TRBs, synchronous command and port-reset completion, short-packet events
//! only on ISP-carrying data TRBs, wire addresses assigned from the slot id).

use std::collections::VecDeque;

use super::super::context;
use super::super::ring::TRB_BYTES;
use super::super::trb::{
    Trb,
    BSR,
    CC_SHORT,
    CC_STALL,
    CC_STOPPED,
    CC_SUCCESS,
    CC_TRANSACTION_ERROR,
    ISP,
    TOGGLE_CYCLE,
    TYPE_ADDRESS_DEVICE,
    TYPE_COMMAND_COMPLETION,
    TYPE_DATA,
    TYPE_DISABLE_SLOT,
    TYPE_ENABLE_SLOT,
    TYPE_LINK,
    TYPE_NOOP_COMMAND,
    TYPE_PORT_STATUS_CHANGE,
    TYPE_RESET_ENDPOINT,
    TYPE_SETUP,
    TYPE_SET_DEQUEUE,
    TYPE_STATUS,
    TYPE_STOP_ENDPOINT,
    TYPE_TRANSFER_EVENT,
};
use super::{MemView, Ports};

/// Completion code 5: TRB error.
const CC_TRB_ERROR: u8 = 5;
/// Completion code 9: no slots available.
const CC_NO_SLOTS: u8 = 9;
/// Completion code 11: slot not enabled.
const CC_SLOT_NOT_ENABLED: u8 = 11;
/// Completion code 19: context state error.
const CC_CONTEXT_STATE: u8 = 19;
/// Completion code 24: command ring stopped.
const CC_COMMAND_RING_STOPPED: u8 = 24;

/// The slot states the controller writes back into the output slot context.
const SLOT_DEFAULT: u32 = 1;
const SLOT_ADDRESSED: u32 = 2;
/// The endpoint state the controller writes back: running.
const EP_RUNNING: u32 = 1;

/// A processed command, for the tests' assertions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandLog {
    /// Enable slot: the slot id handed out.
    EnableSlot { slot: u8 },
    /// Disable slot.
    DisableSlot { slot: u8 },
    /// Address device: the slot, whether the set-address request was blocked, the root port,
    /// the speed id, endpoint 0's max packet size, and the wire address assigned.
    AddressDevice {
        slot: u8,
        bsr: bool,
        port: u8,
        speed: u8,
        max_packet: u16,
        wire_address: u8,
    },
    /// Stop endpoint.
    StopEndpoint { slot: u8, epid: u8 },
    /// Reset endpoint (the recovery from a halted endpoint).
    ResetEndpoint { slot: u8, epid: u8 },
    /// Set TR dequeue pointer.
    SetDequeue {
        slot: u8,
        epid: u8,
        dequeue: u64,
        cycle: bool,
    },
    /// A no-op command.
    Noop,
    /// A command the machine refused, with its completion code.
    Rejected { code: u8 },
}

/// One slot's model.
struct SlotModel {
    enabled: bool,
    port: u8,
    speed: u8,
    wire_address: u8,
    /// Endpoint 0's ring: base, consumer index and cycle state.
    ep0_base: u64,
    ep0_ring_base: u64,
    ep0_index: usize,
    ep0_cycle: bool,
    ep0_stopped: bool,
    ep0_halted: bool,
    /// A NAKed transfer waiting at the consumer, as its setup TRB's bus address.
    inflight: Option<u64>,
}

impl SlotModel {
    const fn new() -> Self {
        SlotModel {
            enabled: false,
            port: 0,
            speed: 0,
            wire_address: 0,
            ep0_base: 0,
            ep0_ring_base: 0,
            ep0_index: 0,
            ep0_cycle: true,
            ep0_stopped: false,
            ep0_halted: false,
            inflight: None,
        }
    }
}

/// The machine.
pub struct Machine {
    ctx_size: usize,
    /// The command ring consumer.
    cmd_base: u64,
    cmd_index: usize,
    cmd_cycle: bool,
    /// The DCBAA base.
    dcbaa: u64,
    /// The event ring producer.
    event_base: u64,
    event_entries: usize,
    event_prod: usize,
    event_cycle: bool,
    event_dp: usize,
    event_ready: bool,
    /// The slot models, 0-based (slot id 1 at index 0).
    slots: Vec<SlotModel>,
    /// The device's queued IN responses.
    responses: VecDeque<Vec<u8>>,
    /// Stall the control transfers' setup stage while set.
    stall: bool,
    /// Refuse Set TR Dequeue commands (a controller that will not move the dequeue pointer).
    fail_set_dequeue: bool,
    /// The processed commands.
    pub log: Vec<CommandLog>,
    /// The SETUP packets that went out on endpoint rings.
    pub setups: Vec<[u8; 8]>,
    /// The OUT data stages seen on endpoint rings.
    pub out_data: Vec<u8>,
}

impl Machine {
    /// A machine for `num_slots` slots with `ctx_size`-byte contexts.
    pub fn new(num_slots: usize, ctx_size: usize) -> Self {
        Machine {
            ctx_size,
            cmd_base: 0,
            cmd_index: 0,
            cmd_cycle: true,
            dcbaa: 0,
            event_base: 0,
            event_entries: 0,
            event_prod: 0,
            event_cycle: true,
            event_dp: 0,
            event_ready: false,
            slots: (0..num_slots).map(|_| SlotModel::new()).collect(),
            responses: VecDeque::new(),
            stall: false,
            fail_set_dequeue: false,
            log: Vec::new(),
            setups: Vec::new(),
            out_data: Vec::new(),
        }
    }

    /// The controller reset: every slot freed, every ring and the event producer back to their
    /// initial state. The device's queued responses and stall survive — they are the attached
    /// device's state, which a host controller reset does not touch (the ports keep their
    /// plugged devices across the reset too).
    pub fn reset(&mut self) {
        for slot in &mut self.slots {
            *slot = SlotModel::new();
        }
        self.cmd_base = 0;
        self.cmd_index = 0;
        self.cmd_cycle = true;
        self.dcbaa = 0;
        self.event_base = 0;
        self.event_entries = 0;
        self.event_prod = 0;
        self.event_cycle = true;
        self.event_dp = 0;
        self.event_ready = false;
    }

    /// The command ring programmed at `base` (the CRCR high write): the consumer starts at the
    /// base with the first pass's cycle bit.
    pub fn command_ring_init(&mut self, base: u64) {
        self.cmd_base = base & !0x3F;
        self.cmd_index = 0;
        self.cmd_cycle = true;
    }

    /// The command ring stopped (the CRCR abort/stop write): a command-ring-stopped event.
    pub fn command_ring_stopped(&mut self, mem: &MemView) {
        self.write_event(
            mem,
            CC_COMMAND_RING_STOPPED,
            0,
            0,
            0,
            0,
            TYPE_COMMAND_COMPLETION,
        );
    }

    /// The DCBAA programmed at `base`.
    pub fn dcbaa_set(&mut self, base: u64) {
        self.dcbaa = base;
    }

    /// The event ring programmed (the ERSTBA high write): the segment table entry at `erst`
    /// names the ring's base and TRB count.
    pub fn event_ring_init(&mut self, mem: &MemView, erst: u64) {
        let base = mem.read_u64(erst);
        let count = mem.read_u32(erst + 8);
        self.event_base = base;
        self.event_entries = count as usize;
        self.event_prod = 0;
        self.event_cycle = true;
        self.event_dp = 0;
        self.event_ready = count > 0;
    }

    /// The event ring dequeue pointer written (ERDP): the producer drops events that would lap
    /// it.
    pub fn event_dp_set(&mut self, erdp: u64) {
        if self.event_ready && erdp >= self.event_base {
            let index = (erdp - self.event_base) / TRB_BYTES as u64;
            if index < self.event_entries as u64 {
                self.event_dp = index as usize;
            }
        }
    }

    /// Queue a device response for the next IN data stage.
    pub fn queue_response(&mut self, bytes: &[u8]) {
        self.responses.push_back(bytes.to_vec());
    }

    /// Stall the control transfers' setup stage while set.
    pub fn set_stall(&mut self, stall: bool) {
        self.stall = stall;
    }

    /// Refuse Set TR Dequeue commands while set.
    pub fn set_fail_set_dequeue(&mut self, fail: bool) {
        self.fail_set_dequeue = fail;
    }

    /// A port status change event for `port`, when the event ring is up.
    pub fn port_event(&mut self, mem: &MemView, port: u8) {
        if !self.event_ready {
            return;
        }
        self.write_event(
            mem,
            CC_SUCCESS,
            u64::from(port) << 24,
            0,
            0,
            0,
            TYPE_PORT_STATUS_CHANGE,
        );
    }

    /// Write one event TRB, dropping it when it would lap the dequeue pointer.
    fn write_event(
        &mut self,
        mem: &MemView,
        code: u8,
        ptr: u64,
        length: u32,
        slot_id: u8,
        epid: u8,
        trb_type: u32,
    ) {
        if !self.event_ready {
            return;
        }
        if (self.event_prod + 1) % self.event_entries == self.event_dp {
            return; // the ring is full: the event is dropped
        }
        let control = (u32::from(slot_id) << 24)
            | (u32::from(epid) << 16)
            | trb_type
            | u32::from(self.event_cycle);
        let trb = Trb::new(ptr, length | (u32::from(code) << 24), control);
        let at = self.event_base + (self.event_prod * TRB_BYTES) as u64;
        mem.write_trb(at, &trb);
        self.event_prod += 1;
        if self.event_prod >= self.event_entries {
            self.event_prod = 0;
            self.event_cycle = !self.event_cycle;
        }
    }

    /// The command doorbell: walk the command ring and answer every command due.
    pub fn process_commands(&mut self, mem: &MemView, ports: &Ports) {
        if self.cmd_base == 0 {
            return;
        }
        loop {
            let bus = self.cmd_base + (self.cmd_index * TRB_BYTES) as u64;
            let trb = mem.read_trb(bus);
            if trb.cycle() != self.cmd_cycle {
                break;
            }
            if trb.trb_type() == TYPE_LINK {
                self.cmd_base = trb.parameter() & !0xF;
                self.cmd_index = 0;
                if trb.control() & TOGGLE_CYCLE != 0 {
                    self.cmd_cycle = !self.cmd_cycle;
                }
                continue;
            }
            self.cmd_index += 1;
            self.command(mem, ports, bus, &trb);
        }
    }

    /// Answer one command TRB at the bus address `bus`.
    fn command(&mut self, mem: &MemView, ports: &Ports, bus: u64, trb: &Trb) {
        let slot_id = trb.slot_id();
        match trb.trb_type() {
            TYPE_ENABLE_SLOT => {
                let free = self.slots.iter().position(|slot| !slot.enabled);
                match free {
                    Some(index) => {
                        self.slots[index].enabled = true;
                        let id = (index + 1) as u8;
                        self.log.push(CommandLog::EnableSlot { slot: id });
                        self.write_event(mem, CC_SUCCESS, bus, 0, id, 0, TYPE_COMMAND_COMPLETION);
                    }
                    None => {
                        self.log.push(CommandLog::Rejected { code: CC_NO_SLOTS });
                        self.write_event(mem, CC_NO_SLOTS, bus, 0, 0, 0, TYPE_COMMAND_COMPLETION);
                    }
                }
            }
            TYPE_DISABLE_SLOT => {
                if !self.slot_enabled(slot_id) {
                    self.refuse(mem, bus, CC_SLOT_NOT_ENABLED);
                    return;
                }
                self.slots[usize::from(slot_id) - 1] = SlotModel::new();
                self.log.push(CommandLog::DisableSlot { slot: slot_id });
                self.write_event(mem, CC_SUCCESS, bus, 0, slot_id, 0, TYPE_COMMAND_COMPLETION);
            }
            TYPE_ADDRESS_DEVICE => {
                self.address_device(mem, ports, bus, trb, slot_id);
            }
            TYPE_STOP_ENDPOINT => {
                let epid = trb.endpoint_id();
                if !self.slot_enabled(slot_id) {
                    self.refuse(mem, bus, CC_SLOT_NOT_ENABLED);
                    return;
                }
                let index = usize::from(slot_id) - 1;
                if self.slots[index].ep0_halted {
                    // A Stop Endpoint command received while the endpoint is Halted has no
                    // effect: Context State Error. The halt is cleared by Reset Endpoint.
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                }
                let inflight = {
                    let slot = &mut self.slots[index];
                    let inflight = slot.inflight.take();
                    slot.ep0_stopped = true;
                    slot.ep0_halted = false;
                    inflight
                };
                if let Some(setup_bus) = inflight {
                    self.write_event(
                        mem,
                        CC_STOPPED,
                        setup_bus,
                        0,
                        slot_id,
                        epid,
                        TYPE_TRANSFER_EVENT,
                    );
                }
                self.log.push(CommandLog::StopEndpoint {
                    slot: slot_id,
                    epid,
                });
                self.write_event(mem, CC_SUCCESS, bus, 0, slot_id, 0, TYPE_COMMAND_COMPLETION);
            }
            TYPE_RESET_ENDPOINT => {
                let epid = trb.endpoint_id();
                if !self.slot_enabled(slot_id) {
                    self.refuse(mem, bus, CC_SLOT_NOT_ENABLED);
                    return;
                }
                let index = usize::from(slot_id) - 1;
                if !self.slots[index].ep0_halted {
                    // Reset Endpoint is only valid from the Halted state.
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                }
                // Halted -> Stopped: the halt (and with TSP clear the data toggle) is cleared
                // and the doorbell re-enabled; the next doorbell ring returns to Running.
                let slot = &mut self.slots[index];
                slot.ep0_halted = false;
                slot.ep0_stopped = true;
                slot.inflight = None;
                self.log.push(CommandLog::ResetEndpoint {
                    slot: slot_id,
                    epid,
                });
                self.write_event(mem, CC_SUCCESS, bus, 0, slot_id, 0, TYPE_COMMAND_COMPLETION);
            }
            TYPE_SET_DEQUEUE => {
                let epid = trb.endpoint_id();
                if !self.slot_enabled(slot_id) {
                    self.refuse(mem, bus, CC_SLOT_NOT_ENABLED);
                    return;
                }
                if self.fail_set_dequeue {
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                }
                let dequeue = trb.parameter();
                let cycle = dequeue & 1 != 0;
                let index = usize::from(slot_id) - 1;
                let slot = &mut self.slots[index];
                if !slot.ep0_stopped {
                    self.log.push(CommandLog::Rejected {
                        code: CC_CONTEXT_STATE,
                    });
                    self.write_event(mem, CC_CONTEXT_STATE, bus, 0, 0, 0, TYPE_COMMAND_COMPLETION);
                    return;
                }
                let base = dequeue & !0xF;
                // The consumer resumes at the dequeue pointer: the segment base stays the
                // ring's, the index walks to the pointer within it.
                slot.ep0_base = slot.ep0_ring_base;
                slot.ep0_index = ((base - slot.ep0_ring_base) / TRB_BYTES as u64) as usize;
                slot.ep0_cycle = cycle;
                slot.ep0_stopped = false;
                slot.ep0_halted = false;
                slot.inflight = None;
                self.log.push(CommandLog::SetDequeue {
                    slot: slot_id,
                    epid,
                    dequeue: base,
                    cycle,
                });
                self.write_event(mem, CC_SUCCESS, bus, 0, slot_id, 0, TYPE_COMMAND_COMPLETION);
            }
            TYPE_NOOP_COMMAND => {
                self.log.push(CommandLog::Noop);
                self.write_event(mem, CC_SUCCESS, bus, 0, 0, 0, TYPE_COMMAND_COMPLETION);
            }
            _ => {
                self.refuse(mem, bus, CC_TRB_ERROR);
            }
        }
    }

    /// Whether `slot_id` names an enabled slot.
    fn slot_enabled(&self, slot_id: u8) -> bool {
        slot_id > 0
            && usize::from(slot_id) <= self.slots.len()
            && self.slots[usize::from(slot_id) - 1].enabled
    }

    /// Refuse a command with the completion code `code`.
    fn refuse(&mut self, mem: &MemView, bus: u64, code: u8) {
        self.log.push(CommandLog::Rejected { code });
        self.write_event(mem, code, bus, 0, 0, 0, TYPE_COMMAND_COMPLETION);
    }

    /// The address-device command: validate the input context, bind the slot to the port, and
    /// write the output context back with the assigned wire address (the slot id, unless the
    /// set-address request is blocked).
    fn address_device(&mut self, mem: &MemView, ports: &Ports, bus: u64, trb: &Trb, slot_id: u8) {
        if !self.slot_enabled(slot_id) {
            self.refuse(mem, bus, CC_SLOT_NOT_ENABLED);
            return;
        }
        let index = usize::from(slot_id) - 1;
        let input = trb.parameter() & !0xF;
        let bsr = trb.control() & BSR != 0;
        // The input control context: no drops, slot and endpoint 0 added.
        let drop = mem.read_u32(input);
        let add = mem.read_u32(input + 4);
        if drop != 0 || add != 0b11 {
            self.refuse(mem, bus, CC_TRB_ERROR);
            return;
        }
        let slot_ctx = input + context::ctx_offset(self.ctx_size, context::INPUT_SLOT) as u64;
        let ep0_ctx = input + context::ctx_offset(self.ctx_size, context::INPUT_EP0) as u64;
        let info = mem.read_u32(slot_ctx);
        let port = (mem.read_u32(slot_ctx + 4) >> 16) as u8;
        let speed = ((info >> 20) & 0xF) as u8;
        let ep0_info = mem.read_u32(ep0_ctx + 4);
        let max_packet = (ep0_info >> 16) as u16;
        let dequeue = mem.read_u64(ep0_ctx + 8);
        // The port must have a device, and no other slot may hold it.
        if port == 0 || ports.speed(port) == 0 {
            self.refuse(mem, bus, CC_TRANSACTION_ERROR);
            return;
        }
        if self
            .slots
            .iter()
            .enumerate()
            .any(|(i, slot)| i != index && slot.enabled && slot.port == port)
        {
            self.refuse(mem, bus, CC_TRB_ERROR);
            return;
        }
        let wire_address = if bsr { 0 } else { slot_id };
        let state = if bsr { SLOT_DEFAULT } else { SLOT_ADDRESSED };
        {
            let slot = &mut self.slots[index];
            slot.port = port;
            slot.speed = speed;
            slot.wire_address = wire_address;
            slot.ep0_ring_base = dequeue & !0xF;
            slot.ep0_base = dequeue & !0xF;
            slot.ep0_index = 0;
            slot.ep0_cycle = dequeue & 1 != 0;
            slot.ep0_stopped = false;
            slot.ep0_halted = false;
            slot.inflight = None;
        }
        // The output context: the slot context's address and state, endpoint 0 running.
        let out = mem.read_u64(self.dcbaa + 8 * u64::from(slot_id));
        mem.write_u32(out + 12, (state << 27) | u32::from(wire_address));
        mem.write_u32(
            out + context::ctx_offset(self.ctx_size, context::DEVICE_EP0) as u64,
            EP_RUNNING,
        );
        self.log.push(CommandLog::AddressDevice {
            slot: slot_id,
            bsr,
            port,
            speed,
            max_packet,
            wire_address,
        });
        self.write_event(mem, CC_SUCCESS, bus, 0, slot_id, 0, TYPE_COMMAND_COMPLETION);
    }

    /// Step the slot's endpoint consumer past its current TRB, following a link TRB when the
    /// next position holds one whose cycle bit matches.
    fn consumer_step(&mut self, mem: &MemView, index: usize) {
        let slot = &mut self.slots[index];
        slot.ep0_index += 1;
        let bus = slot.ep0_base + (slot.ep0_index * TRB_BYTES) as u64;
        let trb = mem.read_trb(bus);
        if trb.cycle() == slot.ep0_cycle && trb.trb_type() == TYPE_LINK {
            slot.ep0_base = trb.parameter() & !0xF;
            slot.ep0_ring_base = slot.ep0_base;
            slot.ep0_index = 0;
            if trb.control() & TOGGLE_CYCLE != 0 {
                slot.ep0_cycle = !slot.ep0_cycle;
            }
        }
    }

    /// An endpoint doorbell: run the endpoint's ring.
    pub fn kick_endpoint(&mut self, mem: &MemView, slot_id: u8, epid: u8) {
        if epid != 1 {
            return; // only endpoint 0 is modelled
        }
        if !self.slot_enabled(slot_id) {
            return;
        }
        let index = usize::from(slot_id) - 1;
        if self.slots[index].ep0_halted {
            return; // the doorbell is disabled while the endpoint is halted
        }
        if self.slots[index].ep0_stopped {
            // Ringing the doorbell transitions a Stopped endpoint back to Running.
            self.slots[index].ep0_stopped = false;
        }
        loop {
            let bus = {
                let slot = &self.slots[index];
                slot.ep0_base + (slot.ep0_index * TRB_BYTES) as u64
            };
            let trb = mem.read_trb(bus);
            if trb.cycle() != self.slots[index].ep0_cycle {
                break;
            }
            if trb.trb_type() == TYPE_LINK {
                let slot = &mut self.slots[index];
                slot.ep0_base = trb.parameter() & !0xF;
                slot.ep0_ring_base = slot.ep0_base;
                slot.ep0_index = 0;
                if trb.control() & TOGGLE_CYCLE != 0 {
                    slot.ep0_cycle = !slot.ep0_cycle;
                }
                continue;
            }
            if trb.trb_type() != TYPE_SETUP {
                break; // unexpected TRB: stop the walk
            }
            if !self.control_td(mem, index, slot_id, bus, &trb) {
                break; // NAKed: the transfer waits at the ring position
            }
        }
    }

    /// Run one control transfer's TD from its setup TRB at `setup_bus`. False when the device
    /// NAKed the data stage (the consumer goes back to the TD, the transfer inflight).
    fn control_td(
        &mut self,
        mem: &MemView,
        index: usize,
        slot_id: u8,
        setup_bus: u64,
        setup: &Trb,
    ) -> bool {
        // The consumer state at the TD's start, restored when the transfer stalls or NAKs.
        let start = (
            self.slots[index].ep0_base,
            self.slots[index].ep0_index,
            self.slots[index].ep0_cycle,
        );
        let packet = setup.parameter().to_le_bytes();
        self.setups.push(packet);
        let trt = (setup.control() >> 16) & 0x3;
        self.consumer_step(mem, index);

        let mut data_bus = 0u64;
        let mut residual = 0u32;
        let mut isp = false;
        if trt != 0 {
            let bus = self.slots[index].ep0_base + (self.slots[index].ep0_index * TRB_BYTES) as u64;
            let data = mem.read_trb(bus);
            if data.trb_type() != TYPE_DATA || data.cycle() != self.slots[index].ep0_cycle {
                return true; // malformed: stop the walk after the setup
            }
            let len = data.status() & 0x1_FFFF;
            let dir_in = data.control() & (1 << 16) != 0;
            let buffer = data.parameter();
            isp = data.control() & ISP != 0;
            data_bus = bus;
            if dir_in {
                let Some(response) = self.responses.pop_front() else {
                    // NAK: the consumer goes back to the TD and the transfer waits.
                    let slot = &mut self.slots[index];
                    slot.ep0_base = start.0;
                    slot.ep0_index = start.1;
                    slot.ep0_cycle = start.2;
                    slot.inflight = Some(setup_bus);
                    return false;
                };
                let moved = response.len().min(len as usize);
                mem.write_bytes(buffer, &response[..moved]);
                if (moved as u32) < len {
                    residual = len - moved as u32;
                }
            } else {
                let mut bytes = vec![0u8; len as usize];
                mem.read_bytes(buffer, &mut bytes);
                self.out_data.extend_from_slice(&bytes);
            }
            self.consumer_step(mem, index);
        }

        // The status TRB.
        let status_bus =
            self.slots[index].ep0_base + (self.slots[index].ep0_index * TRB_BYTES) as u64;
        let status = mem.read_trb(status_bus);
        if status.trb_type() != TYPE_STATUS || status.cycle() != self.slots[index].ep0_cycle {
            return true; // malformed
        }
        self.consumer_step(mem, index);

        if self.stall {
            // The device stalls the transfer: an error event on the setup TRB, the endpoint
            // halted with its consumer back at the TD.
            let slot = &mut self.slots[index];
            slot.ep0_base = start.0;
            slot.ep0_index = start.1;
            slot.ep0_cycle = start.2;
            slot.ep0_halted = true;
            self.write_event(mem, CC_STALL, setup_bus, 0, slot_id, 1, TYPE_TRANSFER_EVENT);
            return true;
        }
        if residual > 0 && isp {
            self.write_event(
                mem,
                CC_SHORT,
                data_bus,
                residual,
                slot_id,
                1,
                TYPE_TRANSFER_EVENT,
            );
        }
        self.write_event(
            mem,
            CC_SUCCESS,
            status_bus,
            0,
            slot_id,
            1,
            TYPE_TRANSFER_EVENT,
        );
        true
    }
}
