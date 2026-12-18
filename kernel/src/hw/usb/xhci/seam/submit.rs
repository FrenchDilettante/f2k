//! Submission: one transfer's URB validated, its slot bound, and its TD queued on the slot's
//! endpoint ring — a control transfer's setup, data and status TRBs on endpoint 0's ring, a bulk
//! transfer's single normal TRB on its endpoint's ring (the endpoint configured from the sniffed
//! descriptor on its first transfer; interrupt endpoints are refused until the interrupt work
//! lands) — plus the intercepted SET_ADDRESS request, which xHCI answers with an address-device
//! command instead of bus traffic.

use super::super::controller::{Pending, Sniff, Xhci};
use super::super::sniff::KIND_INTERRUPT;
use super::super::trb;
use super::super::{write_bytes, Delay, Mmio, EP_RINGS, STAGING_BYTES};
use crate::hw::usb::r#enum::{
    DESC_CONFIG,
    DESC_DEVICE,
    REQ_GET_DESCRIPTOR,
    REQ_SET_ADDRESS,
    REQ_SET_CONFIGURATION,
};
use crate::hw::usb::uhci::transfer::SETUP_BYTES;
use crate::hw::usb::{Completion, CompletionStatus, Transfer, Urb, UrbError};

impl<M: Mmio + Delay> Xhci<'_, M> {
    /// Submit one transfer's URB: validate it, bind its slot, and queue its TD.
    pub(super) fn submit_urb(&mut self, urb: &Urb<'_>) -> Result<(), UrbError> {
        if self.pending.is_some() {
            return Err(UrbError::Busy);
        }
        if self.mem.is_none() || self.faulted || !self.running() {
            return Err(UrbError::NotRunning);
        }
        if urb.endpoint & 0x7F != 0 {
            return self.submit_bulk(urb);
        }
        let (setup, data_len, data_in): ([u8; 8], u32, bool) = match &urb.transfer {
            Transfer::In(buf) => {
                if buf.len() < SETUP_BYTES {
                    return Err(UrbError::Invalid);
                }
                (
                    buf[..SETUP_BYTES].try_into().expect("eight bytes"),
                    (buf.len() - SETUP_BYTES) as u32,
                    true,
                )
            }
            Transfer::Out(buf) => {
                if buf.len() < SETUP_BYTES {
                    return Err(UrbError::Invalid);
                }
                (
                    buf[..SETUP_BYTES].try_into().expect("eight bytes"),
                    (buf.len() - SETUP_BYTES) as u32,
                    false,
                )
            }
        };
        if data_len as usize > STAGING_BYTES {
            return Err(UrbError::TooLarge);
        }
        // SET_ADDRESS never goes out on the bus: the address-device command assigns it.
        if urb.address == 0 && !data_in && setup[0] == 0x00 && setup[1] == REQ_SET_ADDRESS {
            return self.intercept_set_address(urb.endpoint, &setup);
        }
        let index = if urb.address == 0 {
            self.bind_pending_slot()?
        } else {
            self.find_slot(urb.address).ok_or(UrbError::NotEnabled)?
        };
        if self.slots[index].ep0_stale {
            // Brick as designed: the endpoint's controller-side state is unknown after a failed
            // recovery; re-initializing it is later work (see the Endpoint::stale doc in
            // controller.rs).
            return Err(UrbError::NotRunning);
        }
        // The configuration value a configure-endpoint command will name, learned from the
        // SET_CONFIGURATION request as it goes out.
        if setup[0] == 0x00 && setup[1] == REQ_SET_CONFIGURATION {
            self.slots[index].config_value = setup[2];
        }
        self.queue_control(index, urb, &setup, data_len, data_in)
    }

    /// Submit one bulk transfer's URB: bind its slot and endpoint, configure the endpoint on its
    /// first transfer (from the descriptor the configuration sniff recorded), and queue its
    /// single normal TRB on the endpoint's ring, the data staged through the common buffer like a
    /// control transfer's. An interrupt endpoint is refused ([`UrbError::NotRunning`]) until the
    /// interrupt work lands — its polling interval is not programmed yet.
    fn submit_bulk(&mut self, urb: &Urb<'_>) -> Result<(), UrbError> {
        if urb.address == 0 {
            // A bulk transfer to the default address has no slot to bind to.
            return Err(UrbError::NotEnabled);
        }
        let index = self.find_slot(urb.address).ok_or(UrbError::NotEnabled)?;
        let dci = super::super::dci_of(urb.endpoint);
        if usize::from(dci) > EP_RINGS + 1 {
            // No ring for this endpoint number.
            return Err(UrbError::NotRunning);
        }
        let ring_index = usize::from(dci - 2);
        let (data_len, data_in): (u32, bool) = match &urb.transfer {
            Transfer::In(buf) => (buf.len() as u32, true),
            Transfer::Out(buf) => (buf.len() as u32, false),
        };
        if data_len == 0 {
            return Err(UrbError::Invalid);
        }
        if data_len as usize > STAGING_BYTES {
            return Err(UrbError::TooLarge);
        }
        // The endpoint: already configured, or configured now from its sniffed descriptor.
        // Interrupt endpoints are refused either way until the interrupt work lands: their
        // endpoint context's polling interval is not programmed yet, and a zero interval is
        // invalid for an interrupt endpoint.
        if self.slots[index].eps[ring_index].kind == KIND_INTERRUPT {
            return Err(UrbError::NotRunning);
        }
        if self.slots[index].eps[ring_index].address != urb.endpoint {
            if self.slots[index].eps[ring_index].address != 0 {
                // The ring serves a different endpoint.
                return Err(UrbError::NotRunning);
            }
            let sniffed = {
                let slot = &self.slots[index];
                slot.sniffed[..slot.sniffed_count]
                    .iter()
                    .find(|ep| ep.address == urb.endpoint)
                    .copied()
            };
            let Some(sniffed) = sniffed else {
                // No descriptor named this endpoint: the device has no such endpoint.
                return Err(UrbError::NotRunning);
            };
            if sniffed.kind == KIND_INTERRUPT {
                return Err(UrbError::NotRunning);
            }
            self.configure_endpoint(index, dci, sniffed, false)
                .map_err(|_| UrbError::NotRunning)?;
        }
        if self.slots[index].eps[ring_index].stale {
            // Brick as designed: the endpoint's controller-side state is unknown after a failed
            // recovery, and nothing re-configures it yet (see the Endpoint::stale doc in
            // controller.rs).
            return Err(UrbError::NotRunning);
        }
        // An OUT transfer goes out of the staging buffer.
        if !data_in {
            if let Transfer::Out(buf) = &urb.transfer {
                let layout = self.layout;
                let mem = self
                    .mem
                    .as_deref_mut()
                    .expect("the common buffer is attached");
                write_bytes(mem, layout.staging, &buf[..data_len as usize]);
            }
        }
        let layout = self.layout;
        let staging_bus = self.staging_bus();
        let ring_at = layout.slot_ep_rings[index][ring_index];
        let slot_id = self.slots[index].id;
        let data_bus = {
            let slots = &mut self.slots;
            let mem = self
                .mem
                .as_deref_mut()
                .expect("the common buffer is attached");
            let ring = &mut slots[index].eps[ring_index].ring;
            // Preflight the TRB: a refusal leaves nothing on the ring.
            if !ring.can_push() {
                return Err(UrbError::Busy);
            }
            let bus = ring.resume_point().0;
            if !ring.push(
                mem,
                ring_at,
                trb::normal_stage(staging_bus, data_len, data_in),
            ) {
                return Err(UrbError::Busy);
            }
            bus
        };
        // Ring the endpoint's doorbell: the target is the endpoint's DCI.
        self.db_write(u32::from(slot_id), u32::from(dci));
        self.pending = Some(Pending {
            slot: index,
            address: urb.address,
            endpoint: urb.endpoint,
            dci,
            data_len,
            data_in,
            setup: [0; 8],
            setup_bus: 0,
            data_bus,
            status_bus: 0,
            trb_count: 1,
            short: None,
            sniff: Sniff::None,
            synthetic: None,
        });
        Ok(())
    }

    /// Answer a SET_ADDRESS request with an address-device command instead of bus traffic: the
    /// slot is re-addressed with the set-address request unblocked, and the URB reports a
    /// synthetic completion.
    fn intercept_set_address(&mut self, endpoint: u8, setup: &[u8; 8]) -> Result<(), UrbError> {
        let address = u16::from_le_bytes([setup[2], setup[3]]);
        if address == 0 || address > 127 {
            return Err(UrbError::Invalid);
        }
        let index = self.bind_pending_slot()?;
        if self.slots[index].ep0_stale {
            return Err(UrbError::NotRunning);
        }
        let status = match self.address_device(index, false, address as u8) {
            Ok(wire) => {
                self.slots[index].wire_address = wire;
                self.slots[index].enum_address = address as u8;
                CompletionStatus::Completed
            }
            Err(_) => CompletionStatus::Error,
        };
        self.pending = Some(Pending {
            slot: index,
            address: 0,
            endpoint,
            dci: 1,
            data_len: 0,
            data_in: false,
            setup: *setup,
            setup_bus: 0,
            data_bus: 0,
            status_bus: 0,
            trb_count: 0,
            short: None,
            sniff: Sniff::None,
            synthetic: Some(Completion {
                address: 0,
                endpoint,
                status,
                transferred: 0,
            }),
        });
        Ok(())
    }

    /// Queue one control transfer's TD on the slot's endpoint 0 ring and ring its doorbell.
    fn queue_control(
        &mut self,
        index: usize,
        urb: &Urb<'_>,
        setup: &[u8; 8],
        data_len: u32,
        data_in: bool,
    ) -> Result<(), UrbError> {
        let layout = self.layout;
        let staging_bus = self.staging_bus();
        let ring_at = layout.slot_ep0_ring[index];
        let slot_id = self.slots[index].id;
        // An OUT data stage goes out of the staging buffer.
        if !data_in && data_len > 0 {
            if let Transfer::Out(buf) = &urb.transfer {
                let mem = self
                    .mem
                    .as_deref_mut()
                    .expect("the common buffer is attached");
                write_bytes(
                    mem,
                    layout.staging,
                    &buf[SETUP_BYTES..SETUP_BYTES + data_len as usize],
                );
            }
        }
        let trt = if data_len == 0 {
            trb::TRT_NONE
        } else if data_in {
            trb::TRT_IN
        } else {
            trb::TRT_OUT
        };
        let trb_count = if data_len > 0 { 3 } else { 2 };
        let (setup_bus, data_bus, status_bus) = {
            let slots = &mut self.slots;
            let mem = self
                .mem
                .as_deref_mut()
                .expect("the common buffer is attached");
            let ring = &mut slots[index].ep0;
            // Preflight the whole TD: a mid-TD refusal would leave an orphaned partial TD on
            // the ring that the controller would consume ahead of the next submission.
            if !ring.can_push_many(trb_count) {
                return Err(UrbError::Busy);
            }
            let setup_bus = ring.resume_point().0;
            if !ring.push(mem, ring_at, trb::setup_stage(setup, trt)) {
                return Err(UrbError::Busy);
            }
            let mut data_bus = 0;
            if data_len > 0 {
                data_bus = ring.resume_point().0;
                if !ring.push(
                    mem,
                    ring_at,
                    trb::data_stage(staging_bus, data_len, data_in),
                ) {
                    return Err(UrbError::Busy);
                }
            }
            let status_bus = ring.resume_point().0;
            // The status stage's direction is the opposite of the data stage's.
            let status_in = !data_in || data_len == 0;
            if !ring.push(mem, ring_at, trb::status_stage(status_in)) {
                return Err(UrbError::Busy);
            }
            (setup_bus, data_bus, status_bus)
        };
        // Ring the endpoint's doorbell: the target is endpoint 0's DCI.
        self.db_write(u32::from(slot_id), 1);
        // What the data stage is sniffed for: a device descriptor's answer carries
        // bMaxPacketSize0, a configuration descriptor's the endpoint descriptors.
        let sniff =
            if setup[1] == REQ_GET_DESCRIPTOR && setup[2] == 0 && setup[3] == DESC_DEVICE as u8 {
                Sniff::DeviceDescriptor
            } else if setup[1] == REQ_GET_DESCRIPTOR && setup[3] == DESC_CONFIG as u8 {
                Sniff::ConfigDescriptor
            } else {
                Sniff::None
            };
        self.pending = Some(Pending {
            slot: index,
            address: urb.address,
            endpoint: urb.endpoint,
            dci: 1,
            data_len,
            data_in,
            setup: *setup,
            setup_bus,
            data_bus,
            status_bus,
            trb_count,
            short: None,
            sniff,
            synthetic: None,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::vec;

    use super::super::super::sim::{Sim, CAP_LENGTH};
    use super::super::super::{CRCR_CA, OP_CRCR, SPEED_FULL};
    use super::super::tests::{
        get_descriptor,
        plugged_rig,
        read_device_descriptor,
        rig,
        rig_raw,
        DEVICE_8,
    };
    use super::*;
    use crate::hw::usb::HostController;

    /// Submission refusals: a second transfer while one is outstanding, a non-control
    /// endpoint, a malformed URB, an oversized data stage, an address no slot holds, an
    /// address-0 transfer with no port reset pending, and a controller that never ran.
    #[test]
    fn submission_refusals_are_reported() {
        let mut sim = Sim::new();
        sim.plug(1, SPEED_FULL);
        sim.queue_response(&DEVICE_8);
        let mut xhci = plugged_rig(&mut sim);

        // A valid address-0 control transfer is accepted...
        let mut buffer = [0u8; SETUP_BYTES + 8];
        buffer[..SETUP_BYTES].copy_from_slice(&get_descriptor(DESC_DEVICE, 8));
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert!(HostController::submit(&mut xhci, &urb).is_ok());
        }
        // ...and a second one while it is outstanding is busy.
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(HostController::submit(&mut xhci, &urb), Err(UrbError::Busy));
        }
        // The outstanding transfer completes, freeing the controller.
        let mut dest = [0u8; 8];
        let completion = HostController::poll_completion(&mut xhci, &mut dest)
            .expect("the queued response completes the transfer");
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 8);
        assert_eq!(dest, DEVICE_8);

        // A bulk transfer to an address no slot holds is refused at the address (an endpoint
        // with no ring of its own is refused once the slot is addressed — pinned in the bulk
        // tests below).
        {
            let urb = Urb {
                address: 7,
                endpoint: 0x81,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::NotEnabled)
            );
        }
        // A control transfer without its SETUP packet is malformed.
        {
            let mut tiny = [0u8; 4];
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut tiny[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::Invalid)
            );
        }
        // A data stage larger than the staging buffer is refused.
        {
            let mut big = vec![0u8; SETUP_BYTES + STAGING_BYTES + 1];
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut big[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::TooLarge)
            );
        }
        // An address no slot holds is refused.
        {
            let urb = Urb {
                address: 9,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::NotEnabled)
            );
        }

        // An address-0 transfer with no port reset pending has no slot to bind to.
        let mut sim2 = Sim::new();
        let mut xhci2 = rig(&mut sim2);
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci2, &urb),
                Err(UrbError::NotEnabled)
            );
        }

        // A controller that never ran refuses everything.
        let mut sim3 = Sim::new();
        let mut xhci3 = rig_raw(&mut sim3);
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci3, &urb),
                Err(UrbError::NotRunning)
            );
        }
    }

    /// A TD that does not fit the ring is refused before the first TRB is written: no orphaned
    /// partial TD is left for the controller to consume ahead of the next submission.
    #[test]
    fn a_td_that_does_not_fit_the_ring_is_refused_before_any_trb_is_written() {
        let mut sim = Sim::new();
        sim.queue_response(&DEVICE_8);
        let mut xhci = plugged_rig(&mut sim);

        // Bind the slot with one completed transfer (3 TRBs retired, producer at index 3).
        let (completion, _) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::Completed);
        let setups_before = xhci.mmio.setups().len();

        // Fill the ring until a 3-TRB TD no longer fits (29 outstanding of 32 entries).
        let layout = xhci.layout;
        let mut ring = xhci.slots[0].ep0;
        {
            let mem = xhci.mem();
            for _ in 0..29 {
                assert!(ring.push(mem, layout.slot_ep0_ring[0], trb::noop_command()));
            }
        }
        xhci.slots[0].ep0 = ring;
        assert_eq!(xhci.slots[0].ep0.outstanding(), 29);

        let mut buffer = [0u8; SETUP_BYTES + 8];
        buffer[..SETUP_BYTES].copy_from_slice(&get_descriptor(DESC_DEVICE, 8));
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(HostController::submit(&mut xhci, &urb), Err(UrbError::Busy));
        }
        assert_eq!(
            xhci.slots[0].ep0.outstanding(),
            29,
            "no orphaned partial TD was written"
        );
        assert!(xhci.pending.is_none());
        assert_eq!(
            xhci.mmio.setups().len(),
            setups_before,
            "nothing reached the wire"
        );
    }

    /// A wedged command ring never completes a command: the wait times out, the abort runs
    /// (Command Abort written to CRCR), and the faulted controller refuses every later
    /// submission.
    #[test]
    fn a_wedged_command_ring_times_out_aborts_and_faults_the_controller() {
        let mut sim = Sim::new();
        let mut xhci = plugged_rig(&mut sim);
        xhci.mmio.set_stuck_command(true);

        // The first address-0 submit binds a slot, which needs an Enable Slot command; the
        // wedged ring never completes it.
        let mut buffer = [0u8; SETUP_BYTES + 8];
        buffer[..SETUP_BYTES].copy_from_slice(&get_descriptor(DESC_DEVICE, 8));
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::NotRunning)
            );
        }
        assert!(
            xhci.mmio
                .writes
                .iter()
                .any(|&(off, value)| off == CAP_LENGTH + OP_CRCR && value & CRCR_CA != 0),
            "the abort wrote Command Abort to CRCR"
        );
        assert!(xhci.faulted, "the controller is faulted");
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::NotRunning),
                "a faulted controller refuses transfers"
            );
        }
    }
}
