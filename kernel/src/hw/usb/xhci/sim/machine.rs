//! The simulated controller's machine: the command ring consumer that answers enable-slot,
//! address-device, configure-endpoint, stop-endpoint, reset-endpoint and set-dequeue commands,
//! the endpoint ring consumers that run control transfers against the queued device responses
//! and bulk/interrupt transfers against the queued bulk responses, and the event ring producer
//! that writes completion events back — all with the semantics the hardware applies (cycle-bit
//! ring walking with link TRBs, synchronous command and port-reset completion, short-packet
//! events on ISP-carrying data TRBs, wire addresses assigned from the slot id).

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
    TYPE_CONFIGURE_ENDPOINT,
    TYPE_DATA,
    TYPE_DISABLE_SLOT,
    TYPE_ENABLE_SLOT,
    TYPE_LINK,
    TYPE_NOOP_COMMAND,
    TYPE_NORMAL,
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

/// How many endpoint contexts a slot model carries (DCI 1 through 31).
const EP_MODELS: usize = 31;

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
    /// Configure endpoint: the slot, the dropped and the added context flags.
    ConfigureEndpoint { slot: u8, drop: u32, add: u32 },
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

/// One endpoint's model (index 0 is DCI 1, endpoint 0).
struct EpModel {
    /// The endpoint is configured (address-device for endpoint 0, configure-endpoint for the
    /// others): its ring may run.
    configured: bool,
    /// The endpoint's ring: the segment base, the current base (link TRBs followed), the
    /// consumer index and cycle state.
    ring_base: u64,
    base: u64,
    index: usize,
    cycle: bool,
    stopped: bool,
    halted: bool,
    /// A NAKed transfer waiting at the consumer, as its first TRB's bus address.
    inflight: Option<u64>,
    /// The endpoint type and maximum packet size from its context.
    ep_type: u32,
    max_packet: u16,
}

impl EpModel {
    fn new() -> Self {
        EpModel {
            configured: false,
            ring_base: 0,
            base: 0,
            index: 0,
            cycle: true,
            stopped: false,
            halted: false,
            inflight: None,
            ep_type: 0,
            max_packet: 0,
        }
    }
}

/// One slot's model.
struct SlotModel {
    enabled: bool,
    port: u8,
    speed: u8,
    wire_address: u8,
    /// The endpoint models, index 0 = DCI 1.
    eps: Vec<EpModel>,
}

impl SlotModel {
    fn new() -> Self {
        SlotModel {
            enabled: false,
            port: 0,
            speed: 0,
            wire_address: 0,
            eps: (0..EP_MODELS).map(|_| EpModel::new()).collect(),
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
    /// The device's queued control IN responses.
    responses: VecDeque<Vec<u8>>,
    /// The device's queued bulk/interrupt IN responses.
    bulk_responses: VecDeque<Vec<u8>>,
    /// Stall the control transfers' setup stage while set.
    stall: bool,
    /// Stall the bulk/interrupt transfers while set.
    bulk_stall: bool,
    /// Refuse Set TR Dequeue commands (a controller that will not move the dequeue pointer).
    fail_set_dequeue: bool,
    /// The processed commands.
    pub log: Vec<CommandLog>,
    /// The SETUP packets that went out on endpoint rings.
    pub setups: Vec<[u8; 8]>,
    /// The OUT data stages seen on endpoint rings.
    pub out_data: Vec<u8>,
    /// The bulk/interrupt OUT data seen on the extra endpoints' rings.
    pub bulk_out: Vec<u8>,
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
            bulk_responses: VecDeque::new(),
            stall: false,
            bulk_stall: false,
            fail_set_dequeue: false,
            log: Vec::new(),
            setups: Vec::new(),
            out_data: Vec::new(),
            bulk_out: Vec::new(),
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

    /// Queue a device response for the next control IN data stage.
    pub fn queue_response(&mut self, bytes: &[u8]) {
        self.responses.push_back(bytes.to_vec());
    }

    /// Queue a device response for the next bulk/interrupt IN transfer.
    pub fn queue_bulk_response(&mut self, bytes: &[u8]) {
        self.bulk_responses.push_back(bytes.to_vec());
    }

    /// Stall the control transfers' setup stage while set.
    pub fn set_stall(&mut self, stall: bool) {
        self.stall = stall;
    }

    /// Stall the bulk/interrupt transfers while set.
    pub fn set_bulk_stall(&mut self, stall: bool) {
        self.bulk_stall = stall;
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
            TYPE_CONFIGURE_ENDPOINT => {
                self.configure_endpoint(mem, bus, trb, slot_id);
            }
            TYPE_STOP_ENDPOINT => {
                let epid = trb.endpoint_id();
                if !self.slot_enabled(slot_id) {
                    self.refuse(mem, bus, CC_SLOT_NOT_ENABLED);
                    return;
                }
                let Some(ep_index) = self.ep_index(slot_id, epid) else {
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                };
                let index = usize::from(slot_id) - 1;
                if self.slots[index].eps[ep_index].halted {
                    // A Stop Endpoint command received while the endpoint is Halted has no
                    // effect: Context State Error. The halt is cleared by Reset Endpoint.
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                }
                let inflight = {
                    let ep = &mut self.slots[index].eps[ep_index];
                    let inflight = ep.inflight.take();
                    ep.stopped = true;
                    ep.halted = false;
                    inflight
                };
                if let Some(first_bus) = inflight {
                    self.write_event(
                        mem,
                        CC_STOPPED,
                        first_bus,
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
                let Some(ep_index) = self.ep_index(slot_id, epid) else {
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                };
                let index = usize::from(slot_id) - 1;
                if !self.slots[index].eps[ep_index].halted {
                    // Reset Endpoint is only valid from the Halted state.
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                }
                // Halted -> Stopped: the halt (and with TSP clear the data toggle) is cleared
                // and the doorbell re-enabled; the next doorbell ring returns to Running.
                let ep = &mut self.slots[index].eps[ep_index];
                ep.halted = false;
                ep.stopped = true;
                ep.inflight = None;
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
                let Some(ep_index) = self.ep_index(slot_id, epid) else {
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                };
                let dequeue = trb.parameter();
                let cycle = dequeue & 1 != 0;
                let index = usize::from(slot_id) - 1;
                let ep = &mut self.slots[index].eps[ep_index];
                if !ep.stopped {
                    self.refuse(mem, bus, CC_CONTEXT_STATE);
                    return;
                }
                let base = dequeue & !0xF;
                // The consumer resumes at the dequeue pointer: the segment base stays the
                // ring's, the index walks to the pointer within it.
                ep.base = ep.ring_base;
                ep.index = ((base - ep.ring_base) / TRB_BYTES as u64) as usize;
                ep.cycle = cycle;
                ep.stopped = false;
                ep.halted = false;
                ep.inflight = None;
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

    /// The endpoint model index for `epid` (the DCI) on `slot_id`: None when the endpoint is
    /// out of range, or an extra endpoint (DCI 2 and up) that is not configured. Endpoint 0 is
    /// always modelled once the slot exists, as the address-device command sets it up.
    fn ep_index(&self, slot_id: u8, epid: u8) -> Option<usize> {
        if epid == 0 || usize::from(epid) > EP_MODELS {
            return None;
        }
        let index = usize::from(epid) - 1;
        let slot = &self.slots[usize::from(slot_id) - 1];
        if epid > 1 && !slot.eps[index].configured {
            return None;
        }
        Some(index)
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
        let ep_type = (ep0_info >> 3) & 0x7;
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
            slot.eps[0] = EpModel {
                configured: true,
                ring_base: dequeue & !0xF,
                base: dequeue & !0xF,
                index: 0,
                cycle: dequeue & 1 != 0,
                ep_type,
                max_packet,
                ..EpModel::new()
            };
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

    /// The configure-endpoint command: each added endpoint context (DCI 2 and up, at input
    /// context index DCI + 1) sets up that endpoint's ring from its dequeue pointer; each
    /// dropped one disables it. The slot context's fields are read but not validated.
    fn configure_endpoint(&mut self, mem: &MemView, bus: u64, trb: &Trb, slot_id: u8) {
        if !self.slot_enabled(slot_id) {
            self.refuse(mem, bus, CC_SLOT_NOT_ENABLED);
            return;
        }
        let index = usize::from(slot_id) - 1;
        let input = trb.parameter() & !0xF;
        let drop = mem.read_u32(input);
        let add = mem.read_u32(input + 4);
        // The drop flags are applied before the add flags, so a drop-and-add of one endpoint
        // re-initializes it.
        for dci in 2..32u8 {
            if drop & (1u32 << dci) != 0 {
                self.slots[index].eps[usize::from(dci) - 1].configured = false;
            }
        }
        for dci in 2..32u8 {
            let flag = 1u32 << dci;
            if add & flag != 0 {
                let at = input + context::ctx_offset(self.ctx_size, usize::from(dci) + 1) as u64;
                let info = mem.read_u32(at + 4);
                let ep_type = (info >> 3) & 0x7;
                let max_packet = (info >> 16) as u16;
                let dequeue = mem.read_u64(at + 8);
                self.slots[index].eps[usize::from(dci) - 1] = EpModel {
                    configured: true,
                    ring_base: dequeue & !0xF,
                    base: dequeue & !0xF,
                    index: 0,
                    cycle: dequeue & 1 != 0,
                    ep_type,
                    max_packet,
                    ..EpModel::new()
                };
            }
        }
        self.log.push(CommandLog::ConfigureEndpoint {
            slot: slot_id,
            drop,
            add,
        });
        self.write_event(mem, CC_SUCCESS, bus, 0, slot_id, 0, TYPE_COMMAND_COMPLETION);
    }

    /// Step the endpoint's consumer past its current TRB, following a link TRB when the next
    /// position holds one whose cycle bit matches.
    fn consumer_step(&mut self, mem: &MemView, index: usize, ep_index: usize) {
        let ep = &mut self.slots[index].eps[ep_index];
        ep.index += 1;
        let bus = ep.base + (ep.index * TRB_BYTES) as u64;
        let trb = mem.read_trb(bus);
        if trb.cycle() == ep.cycle && trb.trb_type() == TYPE_LINK {
            ep.base = trb.parameter() & !0xF;
            ep.ring_base = ep.base;
            ep.index = 0;
            if trb.control() & TOGGLE_CYCLE != 0 {
                ep.cycle = !ep.cycle;
            }
        }
    }

    /// An endpoint doorbell: run the endpoint's ring.
    pub fn kick_endpoint(&mut self, mem: &MemView, slot_id: u8, epid: u8) {
        if !self.slot_enabled(slot_id) {
            return;
        }
        let Some(ep_index) = self.ep_index(slot_id, epid) else {
            return;
        };
        let index = usize::from(slot_id) - 1;
        if self.slots[index].eps[ep_index].halted {
            return; // the doorbell is disabled while the endpoint is halted
        }
        if self.slots[index].eps[ep_index].stopped {
            // Ringing the doorbell transitions a Stopped endpoint back to Running.
            self.slots[index].eps[ep_index].stopped = false;
        }
        loop {
            let bus = {
                let ep = &self.slots[index].eps[ep_index];
                ep.base + (ep.index * TRB_BYTES) as u64
            };
            let trb = mem.read_trb(bus);
            if trb.cycle() != self.slots[index].eps[ep_index].cycle {
                break;
            }
            if trb.trb_type() == TYPE_LINK {
                let ep = &mut self.slots[index].eps[ep_index];
                ep.base = trb.parameter() & !0xF;
                ep.ring_base = ep.base;
                ep.index = 0;
                if trb.control() & TOGGLE_CYCLE != 0 {
                    ep.cycle = !ep.cycle;
                }
                continue;
            }
            let ran = if epid == 1 {
                if trb.trb_type() != TYPE_SETUP {
                    break; // unexpected TRB: stop the walk
                }
                self.control_td(mem, index, ep_index, slot_id, bus, &trb)
            } else {
                if trb.trb_type() != TYPE_NORMAL {
                    break; // unexpected TRB: stop the walk
                }
                self.bulk_td(mem, index, ep_index, slot_id, bus, &trb)
            };
            if !ran {
                break; // NAKed or stalled: the transfer waits at the ring position
            }
        }
    }

    /// Run one control transfer's TD from its setup TRB at `setup_bus`. False when the device
    /// NAKed the data stage (the consumer goes back to the TD, the transfer inflight).
    fn control_td(
        &mut self,
        mem: &MemView,
        index: usize,
        ep_index: usize,
        slot_id: u8,
        setup_bus: u64,
        setup: &Trb,
    ) -> bool {
        // The consumer state at the TD's start, restored when the transfer stalls or NAKs.
        let start = {
            let ep = &self.slots[index].eps[ep_index];
            (ep.base, ep.index, ep.cycle)
        };
        let packet = setup.parameter().to_le_bytes();
        self.setups.push(packet);
        let trt = (setup.control() >> 16) & 0x3;
        self.consumer_step(mem, index, ep_index);

        let mut data_bus = 0u64;
        let mut residual = 0u32;
        let mut isp = false;
        if trt != 0 {
            let bus = {
                let ep = &self.slots[index].eps[ep_index];
                ep.base + (ep.index * TRB_BYTES) as u64
            };
            let data = mem.read_trb(bus);
            if data.trb_type() != TYPE_DATA || data.cycle() != self.slots[index].eps[ep_index].cycle
            {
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
                    let ep = &mut self.slots[index].eps[ep_index];
                    ep.base = start.0;
                    ep.index = start.1;
                    ep.cycle = start.2;
                    ep.inflight = Some(setup_bus);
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
            self.consumer_step(mem, index, ep_index);
        }

        // The status TRB.
        let status_bus = {
            let ep = &self.slots[index].eps[ep_index];
            ep.base + (ep.index * TRB_BYTES) as u64
        };
        let status = mem.read_trb(status_bus);
        if status.trb_type() != TYPE_STATUS
            || status.cycle() != self.slots[index].eps[ep_index].cycle
        {
            return true; // malformed
        }
        self.consumer_step(mem, index, ep_index);

        if self.stall {
            // The device stalls the transfer: an error event on the setup TRB, the endpoint
            // halted with its consumer back at the TD.
            let ep = &mut self.slots[index].eps[ep_index];
            ep.base = start.0;
            ep.index = start.1;
            ep.cycle = start.2;
            ep.halted = true;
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

    /// Run one bulk/interrupt transfer's normal TRB at `trb_bus`. False when the device NAKed
    /// (no response queued: the transfer waits inflight at the TRB) or stalled the endpoint.
    fn bulk_td(
        &mut self,
        mem: &MemView,
        index: usize,
        ep_index: usize,
        slot_id: u8,
        trb_bus: u64,
        trb: &Trb,
    ) -> bool {
        let epid = ep_index as u8 + 1;
        let len = trb.status() & 0x1_FFFF;
        let dir_in = trb.control() & (1 << 16) != 0;
        let buffer = trb.parameter();
        if self.bulk_stall {
            // The device stalls the endpoint: an error event on the TRB, the endpoint halted
            // with its consumer at the TRB.
            self.slots[index].eps[ep_index].halted = true;
            self.write_event(
                mem,
                CC_STALL,
                trb_bus,
                0,
                slot_id,
                epid,
                TYPE_TRANSFER_EVENT,
            );
            return false;
        }
        if dir_in {
            let Some(response) = self.bulk_responses.pop_front() else {
                // NAK: the transfer waits at the TRB.
                self.slots[index].eps[ep_index].inflight = Some(trb_bus);
                return false;
            };
            let moved = response.len().min(len as usize);
            mem.write_bytes(buffer, &response[..moved]);
            self.consumer_step(mem, index, ep_index);
            let residual = len - moved as u32;
            if residual > 0 {
                // A short packet ends the IN transfer with the bytes actually moved (the
                // driver's TRB carries the interrupt-on-short-packet bit).
                self.write_event(
                    mem,
                    CC_SHORT,
                    trb_bus,
                    residual,
                    slot_id,
                    epid,
                    TYPE_TRANSFER_EVENT,
                );
            } else {
                self.write_event(
                    mem,
                    CC_SUCCESS,
                    trb_bus,
                    0,
                    slot_id,
                    epid,
                    TYPE_TRANSFER_EVENT,
                );
            }
        } else {
            let mut bytes = vec![0u8; len as usize];
            mem.read_bytes(buffer, &mut bytes);
            self.bulk_out.extend_from_slice(&bytes);
            self.consumer_step(mem, index, ep_index);
            self.write_event(
                mem,
                CC_SUCCESS,
                trb_bus,
                0,
                slot_id,
                epid,
                TYPE_TRANSFER_EVENT,
            );
        }
        true
    }
}
