//! The command machinery: submitting commands on the command ring and waiting for their
//! completion events, and the device slot management built on them — enable slot, address
//! device (with the set-address request blocked for the first descriptor read, then unblocked
//! to assign the address), disable slot, and the binding of the enumeration path's address-0
//! transfers to a slot.
//!
//! A command is pushed on the command ring, the command doorbell is rung, and the event ring is
//! polled until the command's completion event arrives. A command that never completes aborts
//! the command ring (the abort bit, then a fresh ring) and marks the controller faulted, so no
//! transfer is submitted onto a wedged ring.
//!
//! Slot binding follows the enumeration path's shape: the hub driver resets one root-hub port
//! at a time and enumerates its device before the next, so the port whose reset most recently
//! completed is the port an address-0 transfer belongs to. The first address-0 transfer on a
//! port enables a slot and addresses it with the set-address request blocked (the device stays
//! at the default address, which is what the first GET_DESCRIPTOR needs); the intercepted
//! SET_ADDRESS request then re-addresses the slot with the request unblocked.

use super::context::{self, ADD_EP0, ADD_SLOT};
use super::controller::{CommandResult, Endpoint, Slot, Xhci};
use super::ring::{Ring, TRB_BYTES};
use super::sniff::{KIND_BULK, KIND_INTERRUPT};
use super::trb::{self, Trb, CC_COMMAND_RING_STOPPED, CC_SUCCESS};
use super::{
    Delay,
    Mmio,
    COMMAND_WAIT_US,
    CRCR_CA,
    CRCR_CRR,
    CRCR_RCS,
    EP0_ENTRIES,
    EP_ENTRIES,
    EP_RINGS,
    OP_CRCR,
    POLL_US,
    PORTSC_CCS,
    PORTSC_SPEED_MASK,
    RESET_WAIT_US,
};
use crate::hw::usb::UrbError;

/// Completion code 5: TRB error (used when the command ring itself is full).
const CC_TRB_ERROR: u8 = 5;

impl<M: Mmio + Delay> Xhci<'_, M> {
    /// Submit one command TRB and wait for its completion event. `Err(code)` carries the
    /// completion code when the command failed, and [`CC_COMMAND_RING_STOPPED`] when it never
    /// completed (the ring was aborted and the controller marked faulted).
    pub(crate) fn command(&mut self, trb: Trb) -> Result<CommandResult, u8> {
        let bus = self.cmd.resume_point().0;
        {
            let layout = self.layout;
            let cmd = &mut self.cmd;
            let mem = self
                .mem
                .as_deref_mut()
                .expect("the common buffer is attached");
            if !cmd.push(mem, layout.command_ring, trb) {
                return Err(CC_TRB_ERROR);
            }
        }
        self.db_write(0, 0);
        let mut waited = 0;
        loop {
            self.pump(&mut [], false);
            if let Some(result) = self.command_result.take() {
                if result.ptr == bus {
                    return if result.code == CC_SUCCESS {
                        Ok(result)
                    } else {
                        Err(result.code)
                    };
                }
            }
            if waited >= COMMAND_WAIT_US {
                self.abort_command();
                return Err(CC_COMMAND_RING_STOPPED);
            }
            self.mmio.delay_us(POLL_US);
            waited += POLL_US;
        }
    }

    /// Abort the command ring after a command timed out: set the abort bit, wait for the ring
    /// to stop, and reprogramme it fresh. The controller is marked faulted: no transfer is
    /// submitted until a reset.
    pub(crate) fn abort_command(&mut self) {
        let low = self.op_read(OP_CRCR);
        self.op_write(OP_CRCR, low | CRCR_CA);
        let high = self.op_read(OP_CRCR + 4);
        self.op_write(OP_CRCR + 4, high);
        let mut waited = 0;
        while self.op_read(OP_CRCR) & CRCR_CRR != 0 {
            if waited >= RESET_WAIT_US {
                break;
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
        self.op_write64(OP_CRCR, self.cmd.base() | u64::from(CRCR_RCS));
        self.faulted = true;
    }

    /// Enable a device slot: the controller hands out a slot id.
    pub(crate) fn enable_slot(&mut self) -> Result<u8, u8> {
        Ok(self.command(trb::enable_slot())?.slot_id)
    }

    /// Disable a slot, freeing the driver's region for it.
    pub(crate) fn disable_slot(&mut self, slot_id: u8) -> Result<(), u8> {
        self.command(trb::disable_slot(slot_id))?;
        if let Some(index) = self.slot_index(slot_id) {
            self.slots[index] = Slot::new();
        }
        Ok(())
    }

    /// Issue an address-device command for the slot at `index`. The input context carries the
    /// slot context (root port, speed, one context entry) and endpoint 0's context (its maximum
    /// packet size and the ring's resume point, so the controller picks the ring up where the
    /// producer continues). With `bsr` the set-address request is blocked and the device stays
    /// at the default address; otherwise `address` is assigned. Returns the wire address the
    /// controller assigned, read back from the output slot context.
    pub(crate) fn address_device(
        &mut self,
        index: usize,
        bsr: bool,
        address: u8,
    ) -> Result<u8, u8> {
        let (slot_id, port, speed, max_packet, dequeue, cycle) = {
            let slot = &self.slots[index];
            (
                slot.id,
                slot.port,
                slot.speed,
                slot.max_packet0,
                slot.ep0.resume_point().0,
                slot.ep0.resume_point().1,
            )
        };
        let input_bus = self.slot_input_bus(index);
        {
            let ctx = self.geom.context_size;
            let input = self.layout.slot_input[index];
            let mem = self
                .mem
                .as_deref_mut()
                .expect("the common buffer is attached");
            for byte in &mut mem[input..input + 33 * ctx] {
                *byte = 0;
            }
            context::write_input_control(
                mem,
                input + context::ctx_offset(ctx, context::INPUT_CONTROL),
                0,
                ADD_SLOT | ADD_EP0,
                0,
            );
            context::write_slot_context(
                mem,
                input + context::ctx_offset(ctx, context::INPUT_SLOT),
                0,
                speed,
                port,
                1,
                address,
            );
            context::write_control_endpoint(
                mem,
                input + context::ctx_offset(ctx, context::INPUT_EP0),
                max_packet,
                dequeue,
                cycle,
                8,
            );
        }
        self.command(trb::address_device(input_bus, slot_id, bsr))?;
        // The assigned address, read back from the output slot context's fourth dword.
        let out_bus = {
            let mem = self.mem.as_deref().expect("the common buffer is attached");
            let dcbaa = self.layout.dcbaa + 8 * usize::from(slot_id);
            u64::from(super::read_u32(mem, dcbaa))
                | (u64::from(super::read_u32(mem, dcbaa + 4)) << 32)
        };
        let mem = self.mem.as_deref().expect("the common buffer is attached");
        Ok((super::read_u32(mem, self.off(out_bus) + 12) & 0xFF) as u8)
    }

    /// The slot an address-0 transfer binds to: the slot of the port whose reset most recently
    /// completed. When the port has no slot yet, one is created — enabled, its regions zeroed
    /// and its endpoint 0 ring started fresh, then addressed with the set-address request
    /// blocked. `Err(NotEnabled)` when no port is pending or the port's device is already
    /// addressed (an address-0 transfer then would belong to a device behind an external hub,
    /// which this change does not support).
    pub(crate) fn bind_pending_slot(&mut self) -> Result<usize, UrbError> {
        let port = self.pending_port.ok_or(UrbError::NotEnabled)?;
        if let Some(index) = self
            .slots
            .iter()
            .position(|slot| slot.id != 0 && slot.port == port)
        {
            let slot = &self.slots[index];
            if slot.wire_address == 0 && slot.enum_address == 0 {
                return Ok(index);
            }
            return Err(UrbError::NotEnabled);
        }
        let slot_id = self.enable_slot().map_err(|_| UrbError::NotRunning)?;
        let Some(index) = self.slot_index(slot_id) else {
            let _ = self.disable_slot(slot_id);
            return Err(UrbError::NotRunning);
        };
        let portsc = self.portsc_read(port);
        if portsc & PORTSC_CCS == 0 {
            let _ = self.disable_slot(slot_id);
            return Err(UrbError::NotEnabled);
        }
        let speed = ((portsc & PORTSC_SPEED_MASK) >> 10) as u8;
        // Zero the slot's regions and start its endpoint 0 ring fresh: no stale cycle bits.
        let ep0_bus = self.slot_ep0_bus(index);
        let device_bus = self.slot_device_bus(index);
        {
            let layout = self.layout;
            let ctx = self.geom.context_size;
            let slots = &mut self.slots;
            let mem = self
                .mem
                .as_deref_mut()
                .expect("the common buffer is attached");
            for byte in &mut mem[layout.slot_device[index]..layout.slot_device[index] + 32 * ctx] {
                *byte = 0;
            }
            for byte in &mut mem[layout.slot_input[index]..layout.slot_input[index] + 33 * ctx] {
                *byte = 0;
            }
            for byte in &mut mem[layout.slot_ep0_ring[index]
                ..layout.slot_ep0_ring[index] + (EP0_ENTRIES + 1) * TRB_BYTES]
            {
                *byte = 0;
            }
            for ring in 0..EP_RINGS {
                let at = layout.slot_ep_rings[index][ring];
                for byte in &mut mem[at..at + (EP_ENTRIES + 1) * TRB_BYTES] {
                    *byte = 0;
                }
            }
            slots[index] = Slot {
                id: slot_id,
                port,
                speed,
                wire_address: 0,
                enum_address: 0,
                max_packet0: 8,
                ep0: Ring::new(ep0_bus, EP0_ENTRIES),
                ep0_stale: false,
                eps: [Endpoint::new(); EP_RINGS],
                sniffed: [super::sniff::SniffedEndpoint {
                    address: 0,
                    kind: 0,
                    max_packet: 0,
                }; super::MAX_SNIFFED],
                sniffed_count: 0,
                config_value: 0,
            };
            slots[index].ep0.reset(mem, layout.slot_ep0_ring[index]);
            // The DCBAA entry points at the slot's device context.
            let dcbaa = layout.dcbaa + 8 * usize::from(slot_id);
            super::write_u32(mem, dcbaa, device_bus as u32);
            super::write_u32(mem, dcbaa + 4, (device_bus >> 32) as u32);
        }
        match self.address_device(index, true, 0) {
            Ok(wire) => {
                self.slots[index].wire_address = wire;
                Ok(index)
            }
            Err(_) => {
                let _ = self.disable_slot(slot_id);
                Err(UrbError::NotRunning)
            }
        }
    }

    /// The slot the enumeration path's `address` belongs to.
    pub(crate) fn find_slot(&self, address: u8) -> Option<usize> {
        (address != 0).then(|| {
            self.slots
                .iter()
                .position(|slot| slot.id != 0 && slot.enum_address == address)
        })?
    }

    /// Issue a configure-endpoint command for the slot at `index`, adding the endpoint at DCI
    /// `dci` described by `ep` (dropping it first when `drop`, which re-initializes the endpoint
    /// and forces its data toggle back to DATA0). The input context carries the slot context
    /// (its context-entries field covering the highest configured DCI) and the endpoint's context
    /// (its transfer type, maximum packet size and ring dequeue point). The endpoint's ring
    /// starts fresh on the first configuration and keeps its producer state on a
    /// re-configuration. `Err` carries the completion code when the command fails.
    pub(crate) fn configure_endpoint(
        &mut self,
        index: usize,
        dci: u8,
        ep: super::sniff::SniffedEndpoint,
        drop: bool,
    ) -> Result<(), u8> {
        let ring_index = usize::from(dci - 2);
        let layout = self.layout;
        let slot_id = self.slots[index].id;
        let (port, speed, wire_address, config_value, already) = {
            let slot = &self.slots[index];
            (
                slot.port,
                slot.speed,
                slot.wire_address,
                slot.config_value,
                slot.eps[ring_index].address != 0,
            )
        };
        // The context-entries field covers the highest DCI configured so far, this one included.
        let mut entries = dci;
        for (i, configured) in self.slots[index].eps.iter().enumerate() {
            if configured.address != 0 {
                entries = entries.max(i as u8 + 2);
            }
        }
        let ep_type = match (ep.kind, ep.address & 0x80 != 0) {
            (KIND_BULK, false) => context::EP_TYPE_BULK_OUT,
            (KIND_BULK, true) => context::EP_TYPE_BULK_IN,
            (KIND_INTERRUPT, false) => context::EP_TYPE_INTERRUPT_OUT,
            _ => context::EP_TYPE_INTERRUPT_IN,
        };
        // The ring's dequeue point: the producer's resume point on a re-configuration, a fresh
        // ring (its link TRB written) on the first configuration.
        let (dequeue, cycle) = if already {
            self.slots[index].eps[ring_index].ring.resume_point()
        } else {
            let bus = self.slot_ep_bus(index, ring_index);
            let at = layout.slot_ep_rings[index][ring_index];
            let mut ring = Ring::new(bus, EP_ENTRIES);
            {
                let mem = self
                    .mem
                    .as_deref_mut()
                    .expect("the common buffer is attached");
                ring.reset(mem, at);
            }
            self.slots[index].eps[ring_index].ring = ring;
            ring.resume_point()
        };
        let input_bus = self.slot_input_bus(index);
        {
            let ctx = self.geom.context_size;
            let input = layout.slot_input[index];
            let mem = self
                .mem
                .as_deref_mut()
                .expect("the common buffer is attached");
            for byte in &mut mem[input..input + 33 * ctx] {
                *byte = 0;
            }
            context::write_input_control(
                mem,
                input + context::ctx_offset(ctx, context::INPUT_CONTROL),
                if drop { 1u32 << dci } else { 0 },
                ADD_SLOT | (1u32 << dci),
                config_value,
            );
            context::write_slot_context(
                mem,
                input + context::ctx_offset(ctx, context::INPUT_SLOT),
                0,
                speed,
                port,
                entries,
                wire_address,
            );
            context::write_endpoint(
                mem,
                input + context::ctx_offset(ctx, usize::from(dci) + 1),
                ep_type,
                ep.max_packet,
                dequeue,
                cycle,
                ep.max_packet,
                0,
            );
        }
        self.command(trb::configure_endpoint(input_bus, slot_id))?;
        // Record the endpoint: configured, running, its toggle in step with the device's.
        let ring = self.slots[index].eps[ring_index].ring;
        self.slots[index].eps[ring_index] = Endpoint {
            address: ep.address,
            kind: ep.kind,
            max_packet: ep.max_packet,
            ring,
            stale: false,
            toggle_unknown: false,
        };
        Ok(())
    }
}
