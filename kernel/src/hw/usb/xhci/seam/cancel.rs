//! Cancellation: the outstanding transfer dropped, its endpoint stopped, and the dequeue pointer
//! moved past the abandoned TRBs to where the producer continues, so the ring stays consistent.

use super::super::controller::Xhci;
use super::super::trb;
use super::super::{Delay, Mmio};
use crate::hw::usb::{Completion, CompletionStatus};

impl<M: Mmio + Delay> Xhci<'_, M> {
    /// Cancel the outstanding transfer: stop its endpoint and move the dequeue pointer past the
    /// abandoned TRBs to where the producer continues, so the ring stays consistent.
    pub(super) fn cancel_pending(&mut self) -> Option<Completion> {
        let pending = self.pending.take()?;
        let completion = Completion {
            address: pending.address,
            endpoint: pending.endpoint,
            status: CompletionStatus::Cancelled,
            transferred: 0,
        };
        if pending.synthetic.is_some() || self.faulted || !self.running() {
            return Some(completion);
        }
        let slot_id = self.slots[pending.slot].id;
        let dci = pending.dci;
        let (dequeue, cycle) = if dci == 1 {
            self.slots[pending.slot].ep0.resume_point()
        } else {
            self.slots[pending.slot].eps[usize::from(dci - 2)]
                .ring
                .resume_point()
        };
        let stopped = self.command(trb::stop_endpoint(slot_id, dci)).is_ok();
        let dequeued = stopped && {
            self.command(trb::set_dequeue(dequeue, cycle, slot_id, dci))
                .is_ok()
        };
        // Retire the abandoned TD either way, so the producer's accounting stays consistent;
        // when the controller did not move past it, the endpoint is marked stale and refuses
        // further submissions, so the TRBs are never reused underneath a controller that still
        // targets them.
        if dci == 1 {
            self.slots[pending.slot].ep0.retire(pending.trb_count);
            if !dequeued {
                self.slots[pending.slot].ep0_stale = true;
            }
        } else {
            let ep = &mut self.slots[pending.slot].eps[usize::from(dci - 2)];
            ep.ring.retire(pending.trb_count);
            if !dequeued {
                ep.stale = true;
            }
            // The driver cannot tell whether any packet moved before the cancel, so the toggle
            // is treated as unknown after every bulk cancel: the device may be one toggle out of
            // step with the host. The next toggle reset re-configures the endpoint to force both
            // sides back to DATA0 — a needless drop-and-add when nothing moved, the conservative
            // choice until the driver can see the controller's progress.
            ep.toggle_unknown = true;
        }
        Some(completion)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::sim::{CommandLog, Sim};
    use super::super::tests::{get_descriptor, plugged_rig, read_device_descriptor, DEVICE_8};
    use super::*;
    use crate::hw::usb::r#enum::DESC_DEVICE;
    use crate::hw::usb::uhci::transfer::SETUP_BYTES;
    use crate::hw::usb::{HostController, Transfer, Urb, UrbError};

    /// A transfer whose device NAKs forever times out, the cancel stops the endpoint and moves
    /// its dequeue pointer past the abandoned TD, and the ring takes the next transfer.
    #[test]
    fn a_naked_transfer_times_out_and_the_cancel_recovers_the_ring() {
        let mut sim = Sim::new();
        let mut xhci = plugged_rig(&mut sim);

        // A GET_DESCRIPTOR with no response queued: the device NAKs forever.
        let (completion, _) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::TimedOut);
        // The cancel stopped the endpoint and moved its dequeue pointer past the abandoned TD.
        let log = xhci.mmio.command_log();
        assert!(log.contains(&CommandLog::StopEndpoint { slot: 1, epid: 1 }));
        assert!(matches!(
            log.last(),
            Some(CommandLog::SetDequeue {
                slot: 1,
                epid: 1,
                ..
            })
        ));

        // The ring is usable again: with a response queued the same request completes.
        xhci.mmio.queue_response(&DEVICE_8);
        let (completion, data) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 8);
        assert_eq!(data, DEVICE_8);
    }

    /// A cancel whose Set TR Dequeue is refused still retires the abandoned TD and marks the
    /// slot stale, so the ring is never reused underneath a controller that still targets the
    /// abandoned TRBs.
    #[test]
    fn a_failed_set_dequeue_on_cancel_retires_and_marks_the_slot_stale() {
        let mut sim = Sim::new();
        let mut xhci = plugged_rig(&mut sim);
        xhci.mmio.set_fail_set_dequeue(true);

        // A NAKed transfer times out; the cancel's Stop Endpoint succeeds but Set TR Dequeue
        // is refused (context state error).
        let (completion, _) = read_device_descriptor(&mut xhci, 8, 2_000);
        assert_eq!(completion.status, CompletionStatus::TimedOut);
        let log = xhci.mmio.command_log();
        assert!(log.contains(&CommandLog::StopEndpoint { slot: 1, epid: 1 }));
        assert!(matches!(log.last(), Some(CommandLog::Rejected { .. })));
        // The TD's TRBs are retired all the same, and the slot refuses further submissions.
        assert_eq!(xhci.slots[0].ep0.outstanding(), 0);
        assert!(xhci.slots[0].ep0_stale);

        xhci.mmio.set_fail_set_dequeue(false);
        xhci.mmio.queue_response(&DEVICE_8);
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
                Err(UrbError::NotRunning),
                "a stale slot refuses transfers"
            );
        }
    }
}
