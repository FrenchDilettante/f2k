//! Completion: the event ring drained, transfer events matched to the outstanding transfer, and
//! the transfer finished — an IN data stage copied back out of the staging buffer, bMaxPacketSize0
//! sniffed out of a device-descriptor answer, the endpoint descriptors sniffed out of a
//! configuration-descriptor answer, the TD's TRBs retired, and a halted endpoint recovered after
//! an error completion.

use super::super::controller::{CommandResult, Sniff, Xhci};
use super::super::sniff::{self, SniffedEndpoint};
use super::super::trb::{
    self,
    Trb,
    CC_SHORT,
    CC_STALL,
    CC_SUCCESS,
    TYPE_COMMAND_COMPLETION,
    TYPE_PORT_STATUS_CHANGE,
    TYPE_TRANSFER_EVENT,
};
use super::super::{read_bytes, Delay, Mmio, MAX_SNIFFED, RUN_ERDP, SPEED_SUPER};
use crate::hw::usb::{Completion, CompletionStatus};

impl<M: Mmio + Delay> Xhci<'_, M> {
    /// Poll the outstanding transfer: drain the event ring, completing the transfer when its
    /// event arrived. A controller that halted or faulted under the transfer fails it at once.
    pub(super) fn poll(&mut self, in_dest: &mut [u8]) -> Option<Completion> {
        if let Some(pending) = &self.pending {
            if let Some(completion) = pending.synthetic {
                self.pending = None;
                return Some(completion);
            }
        }
        self.pending.as_ref()?;
        if let Some(completion) = self.pump(in_dest, true) {
            return Some(completion);
        }
        if self.faulted || !self.running() {
            return self.abandon(CompletionStatus::Error);
        }
        None
    }

    /// Drop the outstanding transfer, reporting it with `status`.
    fn abandon(&mut self, status: CompletionStatus) -> Option<Completion> {
        let pending = self.pending.take()?;
        Some(Completion {
            address: pending.address,
            endpoint: pending.endpoint,
            status,
            transferred: 0,
        })
    }

    /// Drain the event ring. Transfer events complete the outstanding transfer when `complete`
    /// (the command waits drain them uncompleted — the only transfer outstanding during a
    /// command wait is the one being cancelled); command completions are stashed for the command
    /// wait; port status changes are counted. After consuming, ERDP follows the consumer.
    pub(crate) fn pump(&mut self, in_dest: &mut [u8], complete: bool) -> Option<Completion> {
        let mut consumed = false;
        let mut completion = None;
        loop {
            let next = {
                let mem = self.mem.as_deref().expect("the common buffer is attached");
                self.event.next(mem, self.layout.event_ring)
            };
            let Some((_, trb)) = next else { break };
            self.event.advance();
            consumed = true;
            match trb.trb_type() {
                TYPE_TRANSFER_EVENT => {
                    if complete {
                        if let Some(done) = self.transfer_event(trb, in_dest) {
                            completion = Some(done);
                        }
                    }
                }
                TYPE_COMMAND_COMPLETION => {
                    self.command_result = Some(CommandResult {
                        ptr: trb.parameter(),
                        code: trb.completion_code(),
                        slot_id: trb.slot_id(),
                    });
                }
                TYPE_PORT_STATUS_CHANGE => {
                    let port = trb.port_id();
                    if (1..=self.geom.ports).contains(&port) {
                        self.changed_ports |= 1 << (port - 1);
                    }
                }
                _ => {}
            }
        }
        if consumed {
            let erdp = self.event.dequeue_bus();
            self.run_write64(RUN_ERDP, erdp);
        }
        completion
    }

    /// One transfer event for the outstanding transfer: record a short data stage's residual,
    /// or complete the transfer. None when the event is not the transfer's.
    fn transfer_event(&mut self, trb: Trb, in_dest: &mut [u8]) -> Option<Completion> {
        let (slot_index, dci, data_len, setup_bus, data_bus, status_bus, short) = {
            let p = self.pending.as_ref()?;
            (
                p.slot,
                p.dci,
                p.data_len,
                p.setup_bus,
                p.data_bus,
                p.status_bus,
                p.short,
            )
        };
        if trb.slot_id() != self.slots[slot_index].id || trb.endpoint_id() != dci {
            return None;
        }
        let ptr = trb.parameter();
        let code = trb.completion_code();
        if dci != 1 {
            // A bulk or interrupt transfer: its single normal TRB's event completes it, a short
            // packet ending an IN transfer with the bytes actually moved.
            if ptr != data_bus {
                return None;
            }
            let status = match code {
                CC_SUCCESS | CC_SHORT => CompletionStatus::Completed,
                CC_STALL => CompletionStatus::Stalled,
                _ => CompletionStatus::Error,
            };
            let transferred = data_len.saturating_sub(trb.residual());
            return self.finish_transfer(status, transferred, in_dest);
        }
        let is_data = data_bus != 0 && ptr == data_bus;
        let is_setup = ptr == setup_bus;
        let is_status = ptr == status_bus;
        if !is_data && !is_setup && !is_status {
            return None;
        }
        if is_data && code == CC_SHORT {
            // The short-packet event on the data TRB: record the residual; the status stage's
            // event completes the transfer.
            if let Some(p) = self.pending.as_mut() {
                p.short = Some(trb.residual());
            }
            return None;
        }
        let status = match code {
            CC_SUCCESS | CC_SHORT => CompletionStatus::Completed,
            CC_STALL => CompletionStatus::Stalled,
            _ => CompletionStatus::Error,
        };
        let transferred = if is_setup {
            0
        } else if is_data {
            data_len.saturating_sub(trb.residual())
        } else {
            data_len.saturating_sub(short.unwrap_or(0))
        };
        self.finish_transfer(status, transferred, in_dest)
    }

    /// Complete the outstanding transfer with `status` and `transferred`: copy an IN data stage
    /// back out of the staging buffer, sniff what the data stage carries (bMaxPacketSize0 out of
    /// a device-descriptor answer, the endpoint descriptors out of a configuration-descriptor
    /// answer), and retire the TD's TRBs.
    fn finish_transfer(
        &mut self,
        status: CompletionStatus,
        transferred: u32,
        in_dest: &mut [u8],
    ) -> Option<Completion> {
        let p = self.pending.take()?;
        if p.data_in && transferred > 0 {
            let n = (transferred as usize)
                .min(in_dest.len())
                .min(p.data_len as usize);
            let staging = self.layout.staging;
            let mem = self.mem.as_deref().expect("the common buffer is attached");
            read_bytes(mem, staging, &mut in_dest[..n]);
        }
        match p.sniff {
            Sniff::DeviceDescriptor if p.data_in && transferred >= 8 && in_dest.len() >= 8 => {
                // bMaxPacketSize0 is a literal byte count at USB 2 speeds and an exponent of two
                // at SuperSpeed and above (2^v bytes), so the port's speed decides the decode.
                let byte = in_dest[7];
                let max_packet = if self.slots[p.slot].speed >= SPEED_SUPER {
                    (3..=9).contains(&byte).then(|| 1u16 << byte)
                } else {
                    matches!(byte, 8 | 16 | 32 | 64).then(|| u16::from(byte))
                };
                if let Some(max_packet) = max_packet {
                    self.slots[p.slot].max_packet0 = max_packet;
                }
            }
            Sniff::ConfigDescriptor if p.data_in && transferred > 0 => {
                // The endpoint descriptors, remembered for the configure-endpoint command their
                // first transfer triggers. An address already remembered is not recorded twice.
                let n = (transferred as usize).min(in_dest.len());
                let mut found = [SniffedEndpoint {
                    address: 0,
                    kind: 0,
                    max_packet: 0,
                }; MAX_SNIFFED];
                let count = sniff::parse_endpoints(&in_dest[..n], &mut found);
                let slot = &mut self.slots[p.slot];
                for ep in &found[..count] {
                    if slot.sniffed[..slot.sniffed_count]
                        .iter()
                        .any(|seen| seen.address == ep.address)
                    {
                        continue;
                    }
                    if slot.sniffed_count < MAX_SNIFFED {
                        slot.sniffed[slot.sniffed_count] = *ep;
                        slot.sniffed_count += 1;
                    }
                }
            }
            _ => {}
        }
        if status == CompletionStatus::Completed {
            // The controller consumed the whole TD.
            self.retire(p.slot, p.dci, p.trb_count);
        } else {
            // The controller stopped mid-TD and halted the endpoint: recover it before
            // retiring, so the next submission starts from a fresh TD instead of re-executing
            // the abandoned one.
            self.recover_endpoint(p.slot, p.dci, p.trb_count);
        }
        Some(Completion {
            address: p.address,
            endpoint: p.endpoint,
            status,
            transferred,
        })
    }

    /// Count the TD's TRBs as retired on the ring the transfer ran on.
    fn retire(&mut self, index: usize, dci: u8, trb_count: usize) {
        if dci == 1 {
            self.slots[index].ep0.retire(trb_count);
        } else {
            self.slots[index].eps[usize::from(dci - 2)]
                .ring
                .retire(trb_count);
        }
    }

    /// Recover an endpoint after an error completion halted it mid-TD: Reset Endpoint clears the
    /// halt (and, with the transfer-state-preserve flag clear, the data toggle), then Set TR
    /// Dequeue moves the controller past the abandoned TD to where the producer continues, so
    /// the next doorbell starts at a fresh TD. The TD's TRBs are retired either way; when a
    /// command fails the endpoint is marked stale and refuses further submissions — brick as
    /// designed, so the ring is never reused underneath a controller that still targets the
    /// abandoned TRBs (nothing re-configures a stale endpoint yet; see the Endpoint::stale doc in
    /// controller.rs).
    fn recover_endpoint(&mut self, index: usize, dci: u8, trb_count: usize) {
        let slot_id = self.slots[index].id;
        let (dequeue, cycle) = if dci == 1 {
            self.slots[index].ep0.resume_point()
        } else {
            self.slots[index].eps[usize::from(dci - 2)]
                .ring
                .resume_point()
        };
        let recovered = self.command(trb::reset_endpoint(slot_id, dci)).is_ok() && {
            self.command(trb::set_dequeue(dequeue, cycle, slot_id, dci))
                .is_ok()
        };
        self.retire(index, dci, trb_count);
        if dci == 1 {
            if !recovered {
                self.slots[index].ep0_stale = true;
            }
        } else {
            let ep = &mut self.slots[index].eps[usize::from(dci - 2)];
            if !recovered {
                ep.stale = true;
            } else {
                // The reset cleared the halt and returned the host-side toggle to DATA0.
                ep.toggle_unknown = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::sim::{CommandLog, Sim};
    use super::super::tests::{plugged_rig, plugged_rig_speed, read_device_descriptor, DEVICE_8};
    use super::*;
    use crate::hw::usb::r#enum::{setup_packet, REQ_SET_ADDRESS};
    use crate::hw::usb::{wait, HostController, Transfer, Urb};

    /// A stalled control transfer reports [`CompletionStatus::Stalled`].
    #[test]
    fn a_stalled_transfer_reports_stalled() {
        let mut sim = Sim::new();
        sim.queue_response(&DEVICE_8);
        let mut xhci = plugged_rig(&mut sim);
        xhci.mmio.set_stall(true);

        let (completion, _) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::Stalled);
        assert_eq!(completion.transferred, 0);
    }

    /// A short IN read: the data stage's short-packet event records the residual, the status
    /// stage's event completes the transfer with the bytes actually moved, copied back.
    #[test]
    fn a_short_in_read_reports_the_bytes_actually_moved() {
        let mut sim = Sim::new();
        // The device answers an 18-byte request with its 8-byte prefix.
        sim.queue_response(&DEVICE_8);
        let mut xhci = plugged_rig(&mut sim);

        let (completion, data) = read_device_descriptor(&mut xhci, 18, 2_000);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 8);
        assert_eq!(&data[..8], &DEVICE_8);
    }

    /// A SuperSpeed port decodes bMaxPacketSize0 as an exponent of two: the descriptor's 9
    /// means 512 bytes, and the address-device command that assigns the address programs
    /// endpoint 0 with 512, not the raw byte.
    #[test]
    fn a_superspeed_port_decodes_the_max_packet_exponent() {
        let mut sim = Sim::new();
        // bcdUSB 3.00, bMaxPacketSize0 = 9 (2^9 = 512 bytes).
        const DEVICE_8_SS: [u8; 8] = [0x12, 0x01, 0x00, 0x03, 0x00, 0x00, 0x00, 0x09];
        sim.queue_response(&DEVICE_8_SS);
        let mut xhci = plugged_rig_speed(&mut sim, SPEED_SUPER);

        let (completion, data) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(data, DEVICE_8_SS);
        assert_eq!(xhci.slots[0].max_packet0, 512, "2^9 bytes");

        // The intercepted SET_ADDRESS re-addresses the slot with the learned max packet.
        let setup = setup_packet(0x00, REQ_SET_ADDRESS, 7, 0, 0);
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x00,
                transfer: Transfer::Out(&setup),
            };
            wait::submit(&mut xhci, &urb).expect("the intercept is accepted");
        }
        let mut dest: [u8; 0] = [];
        let completion = HostController::poll_completion(&mut xhci, &mut dest)
            .expect("the synthetic completion");
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert!(matches!(
            xhci.mmio.command_log().last(),
            Some(CommandLog::AddressDevice {
                bsr: false,
                max_packet: 512,
                ..
            })
        ));
    }

    /// A USB 2 port keeps the literal decode: a descriptor byte that is no valid USB 2 max
    /// packet size learns nothing.
    #[test]
    fn a_usb2_port_keeps_the_literal_max_packet_decode() {
        let mut sim = Sim::new();
        // bMaxPacketSize0 = 9 is an exponent form, invalid as a USB 2 byte count.
        const DEVICE_8_BAD: [u8; 8] = [0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x09];
        sim.queue_response(&DEVICE_8_BAD);
        let mut xhci = plugged_rig(&mut sim);

        let (completion, _) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(xhci.slots[0].max_packet0, 8, "the default is kept");
    }

    /// A stalled transfer recovers the endpoint: the halt is cleared with Reset Endpoint and
    /// the dequeue pointer moved past the abandoned TD, so the next submission on the same
    /// slot completes instead of being accepted and never finishing.
    #[test]
    fn a_stalled_transfer_recovers_the_endpoint_for_the_next_submission() {
        let mut sim = Sim::new();
        sim.queue_response(&DEVICE_8);
        let mut xhci = plugged_rig(&mut sim);
        xhci.mmio.set_stall(true);

        let (completion, _) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::Stalled);
        // The recovery cleared the halt and moved the dequeue past the abandoned TD.
        let log = xhci.mmio.command_log();
        assert!(log.contains(&CommandLog::ResetEndpoint { slot: 1, epid: 1 }));
        assert!(matches!(
            log.last(),
            Some(CommandLog::SetDequeue {
                slot: 1,
                epid: 1,
                ..
            })
        ));
        assert!(!xhci.slots[0].ep0_stale);
        assert_eq!(
            xhci.slots[0].ep0.outstanding(),
            0,
            "the abandoned TD is retired"
        );

        // The next transfer on the same slot completes.
        xhci.mmio.set_stall(false);
        xhci.mmio.queue_response(&DEVICE_8);
        let (completion, data) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(data, DEVICE_8);
    }
}
