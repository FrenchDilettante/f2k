//! The [`HostController`] seam for the UHCI driver: the trait's operations over the register
//! machine in [`super`] — bring-up over the controller's frame list, the root-hub port
//! operations, transfer submission and completion over the queue heads ([`qh`]), and the
//! interrupt entry.

use super::delay::Delay;
use super::*;
use crate::hw::usb::{
    Completion,
    CompletionStatus,
    HostController,
    InterruptEvent,
    PortStatus,
    Step,
    Urb,
    UrbError,
};

/// How long [`Uhci::await_unlinked_frame`] waits between reads of the frame number, in µs.
const UNLINK_POLL_US: u32 = 100;
/// The longest [`Uhci::await_unlinked_frame`] waits, in µs: two frames. A running controller
/// moves the frame number on within one; one that does not is halted and reads no schedule.
const UNLINK_WAIT_US: u32 = 2_000;
/// How many frame boundaries [`Uhci::await_unlinked_frame`] waits out at most while repairing
/// controller write-backs ([`qh::quiesce`]): each repair follows a TD that completed, and a
/// chain is at most the chain area long.
const UNLINK_ROUNDS: usize = TD_SLOTS - qh::QH_SLOTS + 1;

impl<IO: Io + Delay> Uhci<'_, IO> {
    /// Before the TD slots and staging buffer are reused: when the last transfer's queue
    /// stopped early and was unlinked, wait until the frame number has moved past the frame it
    /// was unlinked in, so the controller is no longer running any of its TDs (UHCI 1.1 section
    /// 3.4: the controller reads a queue's element only while it walks that frame's schedule,
    /// and finishes a transaction and its write-back inside the frame). A transfer abandoned
    /// while a TD was active ([`qh::abandon`]) may have had its queue re-linked by the
    /// write-back of the TD the controller was running: once the frame has moved on, the queue
    /// heads are checked and, if so, repaired ([`qh::quiesce`]) and one more frame boundary
    /// awaited. Each wait goes through [`Delay`], at most [`UNLINK_WAIT_US`] a round; it holds
    /// no lock of the driver's own (a caller's lock, if any, stays held across it).
    fn await_unlinked_frame(&mut self) {
        let Some(mut frame) = self.unlinked_at.take() else {
            return;
        };
        for _ in 0..UNLINK_ROUNDS {
            let mut waited = 0;
            while self.frame_number() == frame && waited < UNLINK_WAIT_US {
                self.io.delay_us(UNLINK_POLL_US);
                waited += UNLINK_POLL_US;
            }
            let Some(tds) = self.tds.as_deref_mut() else {
                return;
            };
            if !qh::quiesce(tds) {
                return;
            }
            frame = self.frame_number();
        }
    }

    /// Take the outstanding transfer back before it finished ([`qh::abandon`]) and report it
    /// with `status`: pending cleared, the frame noted so the next submit waits out the frame
    /// boundary, and a bulk endpoint's toggle advanced by the packets the retired TDs moved —
    /// the host's best knowledge; the packet on the wire at the abandon is not counted (see
    /// [`HostController::cancel`] for the contract). None when nothing was outstanding.
    fn abandon(&mut self, status: CompletionStatus) -> Option<Completion> {
        let pending = self.pending.take()?;
        let tds = self.tds.as_deref_mut()?;
        let completion = qh::abandon(tds, &pending, status).completion;
        self.unlinked_at = Some(self.frame_number());
        if pending.bulk {
            let packets = transfer::bulk_packets(completion.transferred);
            self.toggles
                .advance(pending.address, pending.endpoint, packets);
        }
        Some(completion)
    }
}

// --- The HostController seam ---------------------------------------------------------------------

impl<IO: Io + Delay + Send> HostController for Uhci<'_, IO> {
    /// The full bring-up: the pure sequence [`bring_up`] runs over the frame list this
    /// controller was built with. False when it carries no frame list or the reset never
    /// completes.
    fn bring_up(&mut self, report: &mut dyn FnMut(Step)) -> bool {
        let Some(entries) = self.frame_list.take() else {
            return false;
        };
        let bus = self.frame_list_bus;
        let up = bring_up(self, bus, &mut *entries, report);
        self.frame_list = Some(entries);
        up.is_some()
    }

    /// The host controller reset alone (USBCMD HCRESET, polled until the controller clears it).
    fn reset(&mut self) -> bool {
        self.host_reset()
    }

    /// The root hub carries [`ROOT_HUB_PORTS`] ports.
    fn port_count(&self) -> u8 {
        ROOT_HUB_PORTS
    }

    /// The port's PORTSC, translated into the seam's flags ([`port::port_status`]).
    fn port_status(&mut self, port: u8) -> PortStatus {
        port::port_status(self.read_portsc(port))
    }

    /// Nothing to do: UHCI root ports have no power switch (they are powered whenever the
    /// controller is, and the status reports them powered). In particular this never touches
    /// Suspend.
    fn port_power(&mut self, _port: u8, _on: bool) {}

    /// The timed root-port reset and enable ([`Uhci::reset_port`]). False when a connected
    /// port never enables.
    fn port_reset(&mut self, port: u8) -> bool {
        self.reset_port(port)
    }

    /// Enable or disable a port ([`Uhci::set_port_enabled`]).
    fn port_enable(&mut self, port: u8, on: bool) {
        self.set_port_enabled(port, on);
    }

    /// Submit one transfer: endpoint 0 as a control transfer (its SETUP/DATA/STATUS TD
    /// chain, [`transfer::build_control_chain`]), any other endpoint as a bulk one (its data
    /// TD chain, [`transfer::build_bulk_chain`], starting at the endpoint's tracked data
    /// toggle). The chain is built in the chain area of the schedule's common buffer and then
    /// hung off its queue head ([`qh::link`]), which the controller visits every frame. When the
    /// previous transfer's queue stopped early, the TD slots are reused only after the frame
    /// boundary ([`Uhci::await_unlinked_frame`]). The completion comes back through
    /// [`HostController::poll_completion`]. One transfer is outstanding at a time: a second
    /// submit while one is pending is refused with [`UrbError::Busy`]; a controller built
    /// without a schedule, or halted or faulted ([`Uhci::check_health`]), with
    /// [`UrbError::NotRunning`]; a chain the chain area or staging buffer cannot hold with
    /// [`UrbError::TooLarge`].
    fn submit(&mut self, urb: &Urb<'_>) -> Result<(), UrbError> {
        if self.pending.is_some() {
            return Err(UrbError::Busy);
        }
        if self
            .tds
            .as_ref()
            .is_none_or(|tds| tds.len() <= qh::QH_SLOTS)
            || self.data.is_none()
            || self.frame_list.is_none()
            || self.check_health().is_err()
        {
            return Err(UrbError::NotRunning);
        }
        self.await_unlinked_frame();
        let tds = self.tds.as_deref_mut().expect("checked above");
        let data = self.data.as_deref_mut().expect("checked above");
        let chain = &mut tds[qh::QH_SLOTS..];
        let chain_bus = qh::chain_bus(self.tds_bus);
        let built = if transfer::is_control(urb) {
            transfer::build_control_chain(urb, chain, chain_bus, data, self.data_bus)?
        } else {
            let toggle = self.toggles.get(urb.address, urb.endpoint);
            transfer::build_bulk_chain(urb, chain, chain_bus, data, self.data_bus, toggle)?
        };
        qh::link(tds, self.tds_bus, &built);
        self.pending = Some(built);
        Ok(())
    }

    /// The next completed transfer, if the outstanding one is done ([`qh::poll`]: its queue ran
    /// dry, or stopped on a failed TD or a short packet; a NAKed TD is still running). A
    /// completed IN transfer's data stage is copied back into `in_dest`
    /// ([`transfer::copy_back_in`]) — the caller hands the live URB data-stage slice at each
    /// poll, so no destination is stored in the controller to go stale. The chain is unlinked
    /// from its queue head (noting the frame when the queue stopped early, so the next submit
    /// waits for the frame boundary), a bulk endpoint's data toggle advances by the packets
    /// that moved, and the completion is reported exactly once. A transfer still running on a
    /// controller that halted or faulted ([`Uhci::check_health`]) will never complete: it is
    /// abandoned at once and reported as [`CompletionStatus::Error`].
    fn poll_completion(&mut self, in_dest: &mut [u8]) -> Option<Completion> {
        let pending = *self.pending.as_ref()?;
        let tds = self.tds.as_deref_mut()?;
        let Some(done) = qh::poll(tds, self.tds_bus, &pending) else {
            if self.check_health().is_err() {
                return self.abandon(CompletionStatus::Error);
            }
            return None;
        };
        let tds = self.tds.as_deref_mut()?;
        qh::unlink(tds, pending.queue);
        if done.stopped {
            self.unlinked_at = Some(self.frame_number());
        }
        let completion = done.completion;
        if let Some(data) = self.data.as_deref() {
            transfer::copy_back_in(data, &pending, &completion, in_dest);
        }
        if pending.bulk {
            let packets = transfer::bulk_packets(completion.transferred);
            self.toggles
                .advance(pending.address, pending.endpoint, packets);
        }
        self.pending = None;
        Some(completion)
    }

    /// Abandon the outstanding transfer ([`Uhci::abandon`]): its chain unlinked and its TDs
    /// made inactive at once, the TD slots and staging buffer reused only after the frame
    /// boundary (the next submit's wait), the bulk toggle advanced by the packets the retired
    /// TDs moved. Reported as [`CompletionStatus::Cancelled`].
    fn cancel(&mut self) -> Option<Completion> {
        self.abandon(CompletionStatus::Cancelled)
    }

    /// The register access's clock ([`Delay`]).
    fn delay_us(&mut self, microseconds: u32) {
        self.io.delay_us(microseconds);
    }

    /// Return one bulk endpoint's tracked toggle to DATA0 (endpoint 0's control transfers
    /// carry their own stage toggles, so nothing is tracked for it).
    fn reset_toggle(&mut self, address: u8, endpoint: u8) {
        self.toggles.reset(address, endpoint);
    }

    /// Return every bulk endpoint of one device to DATA0.
    fn reset_device_toggles(&mut self, address: u8) {
        self.toggles.reset_device(address);
    }

    /// The interrupt entry: acknowledge the latched status (USBSTS is write-1-to-clear — the
    /// frame-list interrupt and every other latched bit together), then walk the root-hub
    /// ports and acknowledge each port's change bits (the status-change path), reporting which
    /// ports changed.
    fn handle_interrupt(&mut self) -> InterruptEvent {
        let status = self.status();
        if status != 0 {
            self.clear_status();
        }
        let mut changed_ports = 0u32;
        for port in 1..=self.port_count() {
            if self.ack_port_changes(port) {
                changed_ports |= 1 << (port - 1);
            }
        }
        InterruptEvent {
            status: u32::from(status),
            changed_ports,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;
    use std::vec::Vec;

    use super::super::sim::{Fault, Sim};
    use super::*;
    use crate::hw::usb::{CompletionStatus, Transfer};

    const TDS_BUS: u32 = 0x0050_1000;
    const DATA_BUS: u32 = 0x0050_2000;

    /// Submit one 64-byte (one-packet) bulk transfer, returning the toggle its first TD carries
    /// (DATA1 when true), and run it to completion.
    fn one_packet(uhci: &mut Uhci<'_, &mut Sim>, address: u8, endpoint: u8) -> bool {
        let mut buffer = [0u8; 64];
        let urb = Urb {
            address,
            endpoint,
            transfer: if endpoint & 0x80 != 0 {
                Transfer::In(&mut buffer)
            } else {
                Transfer::Out(&[0x5A; 64])
            },
        };
        HostController::submit(uhci, &urb).expect("accepted");
        let data1 = uhci.io_mut().td(qh::QH_SLOTS).token & td::TOKEN_TOGGLE != 0;
        uhci.io_mut().run_frame();
        uhci.io_mut().run_frame();
        let completion = HostController::poll_completion(uhci, &mut buffer).expect("completed");
        assert_eq!(completion.transferred, 64);
        data1
    }

    /// The seam end to end: two devices on the same endpoint numbers keep their own toggles,
    /// IN and OUT of one number stay apart, and the reset operations return the next transfer
    /// to DATA0.
    #[test]
    fn bulk_toggles_are_kept_per_device_and_direction_and_reset_through_the_seam() {
        let mut sim = Sim::new(0xC000);
        let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        sim.attach_schedule(&mut entries, &mut tds, TDS_BUS);
        sim.attach_data(&mut data, DATA_BUS);
        for _ in 0..8 {
            sim.queue_response(&[0xEF; 64]);
        }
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

        // Device 1's IN 0x81 moves one packet at DATA0: its next transfer is DATA1.
        assert!(!one_packet(&mut uhci, 1, 0x81));
        // Device 2's 0x81 is untouched by device 1's: it starts at DATA0.
        assert!(!one_packet(&mut uhci, 2, 0x81), "device 2 starts at DATA0");
        // Device 1's OUT 0x01 is apart from its IN 0x81.
        assert!(!one_packet(&mut uhci, 1, 0x01), "OUT 0x01 starts at DATA0");
        assert!(
            one_packet(&mut uhci, 1, 0x81),
            "device 1's IN flipped to DATA1"
        );
        assert!(
            one_packet(&mut uhci, 2, 0x81),
            "device 2's IN flipped to DATA1"
        );

        // Device 1's IN moves one more packet (now at DATA1 again); the endpoint reset
        // returns its next transfer to DATA0.
        assert!(!one_packet(&mut uhci, 1, 0x81));
        HostController::reset_toggle(&mut uhci, 1, 0x81);
        assert!(
            !one_packet(&mut uhci, 1, 0x81),
            "the endpoint reset returned it to DATA0"
        );

        // Device 2's OUT 0x02 moves one packet (now at DATA1); the device-wide reset returns
        // it to DATA0.
        assert!(!one_packet(&mut uhci, 2, 0x02));
        HostController::reset_device_toggles(&mut uhci, 2);
        assert!(
            !one_packet(&mut uhci, 2, 0x02),
            "the device reset returned OUT to DATA0"
        );
    }

    /// Each refusal says why: no schedule is [`UrbError::NotRunning`] (and so is a halted
    /// controller); a second submit while one transfer is outstanding is [`UrbError::Busy`],
    /// until the outstanding one completes or is cancelled; a transfer larger than the staging
    /// buffer is [`UrbError::TooLarge`]; an empty bulk transfer or a control transfer without
    /// its SETUP packet is [`UrbError::Invalid`].
    #[test]
    fn each_refused_submission_says_why() {
        let mut sim = Sim::new(0xC000);
        let mut uhci = Uhci::new(&mut sim, 0xC000);
        let setup = [0u8; 8];
        let control = Urb {
            address: 1,
            endpoint: 0x00,
            transfer: Transfer::Out(&setup),
        };
        let refused = |uhci: &mut Uhci<'_, &mut Sim>, urb: &Urb<'_>| {
            HostController::submit(uhci, urb).expect_err("refused")
        };
        assert_eq!(
            refused(&mut uhci, &control),
            UrbError::NotRunning,
            "no schedule"
        );
        assert_eq!(HostController::poll_completion(&mut uhci, &mut []), None);
        assert_eq!(
            HostController::cancel(&mut uhci),
            None,
            "nothing outstanding"
        );

        let mut sim = Sim::new(0xC000);
        let mut uhci = rig(&mut sim);
        let bulk = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0x5A; 64]),
        };
        HostController::submit(&mut uhci, &bulk).expect("accepted");
        assert_eq!(refused(&mut uhci, &bulk), UrbError::Busy);
        assert_eq!(refused(&mut uhci, &control), UrbError::Busy, "any endpoint");
        let cancelled = HostController::cancel(&mut uhci).expect("it was outstanding");
        assert_eq!(cancelled.status, CompletionStatus::Cancelled);
        HostController::submit(&mut uhci, &bulk).expect("accepted after the cancel");
        assert!(HostController::cancel(&mut uhci).is_some());

        let too_large = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0u8; DATA_BYTES + 1]),
        };
        assert_eq!(refused(&mut uhci, &too_large), UrbError::TooLarge);
        let empty = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[]),
        };
        assert_eq!(refused(&mut uhci, &empty), UrbError::Invalid);
        let no_setup = Urb {
            address: 1,
            endpoint: 0x00,
            transfer: Transfer::Out(&setup[..4]),
        };
        assert_eq!(refused(&mut uhci, &no_setup), UrbError::Invalid);

        uhci.write(USBCMD, 0);
        assert_eq!(refused(&mut uhci, &bulk), UrbError::NotRunning, "halted");
    }

    /// A transfer cancelled while its TD is active (the device NAKing it): the queue is
    /// emptied and every TD of the chain inactive at once, the toggle advanced by nothing (no
    /// packet was confirmed), and the next submit reuses the TD slots only after the frame
    /// boundary. If the controller's write-back re-linked the queue in that frame (the TD it
    /// was running completed), the submit repairs it and waits out one more boundary before
    /// building the new chain.
    #[test]
    fn a_transfer_cancelled_while_a_td_is_active_is_quiesced_before_reuse() {
        let mut sim = Sim::new(0xC000);
        sim.regs[USBCMD as usize / 2] |= CMD_RUN;
        sim.set_naks(u32::MAX);
        let mut uhci = rig(&mut sim);
        let urb = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0x5A; 512]),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        uhci.io_mut().run_frame();
        assert!(uhci.io_mut().td(qh::QH_SLOTS).control & td::CTL_NAKED != 0);
        let cancelled = HostController::cancel(&mut uhci).expect("outstanding");
        assert_eq!(cancelled.status, CompletionStatus::Cancelled);
        assert_eq!(cancelled.transferred, 0);
        assert_eq!(uhci.io_mut().td(qh::QH_BULK).control, td::LINK_TERMINATE);
        for slot in qh::QH_SLOTS..qh::QH_SLOTS + 2 {
            assert!(td::is_retired(uhci.io_mut().td(slot).control));
        }
        assert_eq!(HostController::poll_completion(&mut uhci, &mut []), None);

        // The controller's write-back after the unlink: the queue points at TD 1 again.
        uhci.tds.as_deref_mut().unwrap()[qh::QH_BULK].control =
            qh::slot_bus(qh::chain_bus(TDS_BUS), 1);
        uhci.io_mut().set_naks(0);
        let (frame, now) = (uhci.frame_number(), uhci.io_mut().now_us());
        let next = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0x5A; 64]),
        };
        HostController::submit(&mut uhci, &next).expect("accepted");
        assert!(
            uhci.frame_number().wrapping_sub(frame) >= 2,
            "two frame boundaries: the unlink's, and the repair's"
        );
        assert!(uhci.io_mut().now_us() - now <= 2 * u64::from(UNLINK_WAIT_US));
        assert_eq!(
            uhci.io_mut().td(qh::QH_SLOTS).token,
            td::token(td::PID_OUT, 1, 0x02, false, 63),
            "the cancelled transfer confirmed no packet: the toggle is still DATA0"
        );
        let (completion, _) = run(&mut uhci, &mut [], 3);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 64);
    }

    /// A bulk transfer completes through its queue head like a control one: the chain hangs off
    /// the bulk queue head, the simulated controller retires it (a queued response lands in the
    /// staging buffer and is copied back on the poll), the completion sums the TDs' actual
    /// lengths, and the endpoint's data toggle advances by the packets moved.
    #[test]
    fn a_bulk_transfer_completes_through_the_bulk_queue() {
        let mut sim = Sim::new(0xC000);
        let mut entries = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        sim.attach_schedule(&mut entries, &mut tds, 0x0050_1000);
        sim.attach_data(&mut data, 0x0050_2000);
        sim.regs[FRNUM as usize / 2] = 3;
        // The responses the IN TDs draw, in order: the 512-byte transfer is two TDs (256 each),
        // then the 64-byte one.
        sim.queue_response(&[0xAB; 256]);
        sim.queue_response(&[0xAB; 256]);
        sim.queue_response(&[0xEF; 64]);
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

        // A 512-byte bulk IN (two 256-byte TDs) on endpoint 0x81.
        let mut buffer = [0u8; 512];
        let urb = Urb {
            address: 5,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        // The chain hangs off the bulk queue head, which every frame reaches through the
        // control queue head; two TDs, both DATA0 (four packets each).
        assert_eq!(uhci.io_mut().frame_entry(4), TDS_BUS | td::LINK_QUEUE_HEAD);
        assert_eq!(
            uhci.io_mut().td(qh::QH_BULK).control,
            qh::chain_bus(TDS_BUS)
        );
        assert_eq!(
            uhci.io_mut().td(qh::QH_SLOTS).token,
            td::token(td::PID_IN, 5, 0x81, false, 255)
        );
        assert_eq!(
            uhci.io_mut().td(qh::QH_SLOTS + 1).token,
            td::token(td::PID_IN, 5, 0x81, false, 255)
        );
        uhci.io_mut().run_frame();
        uhci.io_mut().run_frame();
        let completion =
            HostController::poll_completion(&mut uhci, &mut buffer).expect("the chain completed");
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 512);
        assert_eq!(buffer, [0xABu8; 512], "the data stage was copied back");
        // Eight packets moved (512 / 64): an even count, so the endpoint's toggle is unchanged.

        // A 64-byte bulk IN is one packet (odd): the endpoint's toggle flips, so the next
        // transfer on it starts at DATA1.
        let mut buffer = [0u8; 64];
        let urb = Urb {
            address: 5,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        uhci.io_mut().run_frame();
        uhci.io_mut().run_frame();
        assert_eq!(
            HostController::poll_completion(&mut uhci, &mut buffer)
                .expect("completed")
                .transferred,
            64
        );
        assert_eq!(buffer, [0xEF; 64]);

        let mut buffer = [0u8; 64];
        let urb = Urb {
            address: 5,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        assert_ne!(
            uhci.io_mut().td(qh::QH_SLOTS).token & td::TOKEN_TOGGLE,
            0,
            "one packet moved before: the toggle flipped to DATA1"
        );
        uhci.io_mut().run_frame();
        uhci.io_mut().run_frame();
        assert!(HostController::poll_completion(&mut uhci, &mut buffer).is_some());
        drop(uhci);
        assert_eq!(
            tds[qh::QH_BULK].control,
            td::LINK_TERMINATE,
            "the chain was unlinked"
        );
    }

    /// The error mapping end to end: a stalled, babbled and CRC/timeout TD chain each complete
    /// with the matching status (and the error interrupt latched for the interrupt entry).
    #[test]
    fn retired_error_tds_map_to_the_completion_status() {
        for (fault, expected) in [
            (Fault::Stall, CompletionStatus::Stalled),
            (Fault::Babble, CompletionStatus::Error),
            (Fault::CrcTimeout, CompletionStatus::Error),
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
            // The first frame runs the chain off the control queue head and the fault stops it;
            // the second runs nothing more.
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

    /// The schedule's arrays, leaked so the Sim's raw views stay valid, and a controller over
    /// them (the skeleton laid by the constructor).
    fn rig(sim: &mut Sim) -> Uhci<'_, &mut Sim> {
        let entries = Box::leak(Box::new([ENTRY_TERMINATE; FRAME_LIST_ENTRIES]));
        let tds = Box::leak(Box::new([Td::default(); TD_SLOTS]));
        let data = Box::leak(Box::new([0u8; DATA_BYTES]));
        sim.attach_schedule(entries, tds, TDS_BUS);
        sim.attach_data(data, DATA_BUS);
        Uhci::with_schedule(
            sim,
            0xC000,
            0x0050_0000,
            entries,
            TDS_BUS,
            tds,
            DATA_BUS,
            data,
        )
    }

    /// Poll, running one frame between polls, for at most `frames` frames: the completion and
    /// the frames it took.
    fn run(uhci: &mut Uhci<'_, &mut Sim>, dest: &mut [u8], frames: u32) -> (Completion, u32) {
        for frame in 0..=frames {
            if let Some(completion) = HostController::poll_completion(uhci, dest) {
                return (completion, frame);
            }
            uhci.io_mut().run_frame();
        }
        panic!("no completion within {frames} frames");
    }

    /// The PIDs of the transactions the simulated device saw complete, in order.
    fn pids(uhci: &mut Uhci<'_, &mut Sim>) -> Vec<u32> {
        uhci.io_mut().retired.iter().map(|t| t & 0xFF).collect()
    }

    /// A GET_DESCRIPTOR(`kind`) control IN to address 1 asking for `buffer.len() - 8` bytes.
    fn get_descriptor(buffer: &mut [u8], kind: u8) -> Urb<'_> {
        let len = (buffer.len() - 8) as u8;
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, kind, 0x00, 0x00, len, 0x00]);
        Urb {
            address: 1,
            endpoint: 0,
            transfer: Transfer::In(buffer),
        }
    }

    /// A device that NAKs the data stage for five frames (busy, as a mass-storage device
    /// reading flash is) still completes the transfer in order, SETUP then DATA then STATUS,
    /// within a few frames of the submit — not after the frame list wraps 1,024 frames later.
    #[test]
    fn a_naked_data_stage_completes_in_order_within_a_few_frames() {
        let mut sim = Sim::new(0xC000);
        sim.regs[FRNUM as usize / 2] = 500;
        sim.queue_response(&[0x12; 18]);
        sim.set_naks(5);
        let mut uhci = rig(&mut sim);
        let mut buffer = [0u8; 8 + 18];
        HostController::submit(&mut uhci, &get_descriptor(&mut buffer, 1)).expect("accepted");
        let (completion, frames) = run(&mut uhci, &mut buffer[8..], 10);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 18);
        assert_eq!(frames, 6, "five NAKed frames, then the answer");
        assert_eq!(pids(&mut uhci), [td::PID_SETUP, td::PID_IN, td::PID_OUT]);
        assert_eq!(&buffer[8..], &[0x12; 18]);
    }

    /// A stall on the first TD of a bulk OUT stops its queue: the transfer completes stalled and
    /// the later TDs never run, however many frames follow.
    #[test]
    fn a_stall_stops_the_queue_and_the_later_tds_never_run() {
        let mut sim = Sim::new(0xC000);
        let mut uhci = rig(&mut sim);
        let urb = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0x5A; 768]),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        uhci.io_mut().set_fault(Some(Fault::Stall));
        let (completion, _) = run(&mut uhci, &mut [], 3);
        assert_eq!(completion.status, CompletionStatus::Stalled);
        for _ in 0..5 {
            uhci.io_mut().run_frame();
        }
        assert_eq!(uhci.io_mut().retired.len(), 1, "only the stalled TD ran");
        let later = uhci.io_mut().td(qh::QH_SLOTS + 1).control;
        assert!(!td::is_retired(later));
    }

    /// A mass-storage exchange whose data stage comes back short: the CBW goes out, the 512-byte
    /// read stops at the 100 bytes the device sent, and the CSW is left for — and read by —
    /// the next transfer instead of being swallowed into the data buffer.
    #[test]
    fn a_short_bulk_in_leaves_the_csw_for_the_next_transfer() {
        let mut sim = Sim::new(0xC000);
        sim.queue_response(&[0xDA; 100]);
        let csw = [0x55, 0x53, 0x42, 0x53, 7, 0, 0, 0, 0x9C, 1, 0, 0, 0];
        sim.queue_response(&csw);
        let mut uhci = rig(&mut sim);
        let cbw = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0x11; 31]),
        };
        HostController::submit(&mut uhci, &cbw).expect("accepted");
        assert_eq!(run(&mut uhci, &mut [], 3).0.transferred, 31);

        let mut data = [0u8; 512];
        let urb = Urb {
            address: 1,
            endpoint: 0x81,
            transfer: Transfer::In(&mut data),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        let (completion, _) = run(&mut uhci, &mut data, 3);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 100);
        assert_eq!(&data[..100], &[0xDA; 100]);
        assert_eq!(&data[100..], &[0u8; 412], "nothing of the CSW in the data");

        let mut status = [0u8; 13];
        let urb = Urb {
            address: 1,
            endpoint: 0x81,
            transfer: Transfer::In(&mut status),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        let (completion, _) = run(&mut uhci, &mut status, 3);
        assert_eq!(completion.transferred, 13);
        assert_eq!(status, csw, "the CSW reached the CSW read");
    }

    /// A control IN whose data stage comes back short (a 9-byte configuration header answering
    /// a 64-byte request) still runs its status stage before completing.
    #[test]
    fn a_short_control_data_stage_still_completes_its_status_stage() {
        let mut sim = Sim::new(0xC000);
        sim.queue_response(&[0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32]);
        let mut uhci = rig(&mut sim);
        let mut buffer = [0u8; 8 + 64];
        HostController::submit(&mut uhci, &get_descriptor(&mut buffer, 2)).expect("accepted");
        let (completion, frames) = run(&mut uhci, &mut buffer[8..], 5);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 9);
        assert_eq!(
            frames, 2,
            "the status stage ran on the frame after the short data"
        );
        assert_eq!(pids(&mut uhci), [td::PID_SETUP, td::PID_IN, td::PID_OUT]);
        assert_eq!(
            buffer[8..17],
            [0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32]
        );
    }

    /// After a transfer whose queue stopped early is unlinked, the next submit reuses the TD
    /// slots only once the running controller's frame number has moved on (the wait runs on
    /// the simulated clock, which runs frames while the controller runs); after a transfer that
    /// ran its queue dry, the next submit does not wait.
    #[test]
    fn the_next_submit_waits_for_the_frame_boundary_after_an_early_stop() {
        let mut sim = Sim::new(0xC000);
        sim.regs[USBCMD as usize / 2] |= CMD_RUN;
        let mut uhci = rig(&mut sim);
        let urb = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0x5A; 64]),
        };
        HostController::submit(&mut uhci, &urb).expect("accepted");
        let (completion, _) = run(&mut uhci, &mut [], 3);
        assert_eq!(completion.status, CompletionStatus::Completed);
        let (frame, now) = (uhci.frame_number(), uhci.io_mut().now_us());
        HostController::submit(&mut uhci, &urb).expect("accepted");
        assert_eq!(
            uhci.io_mut().now_us(),
            now,
            "no wait after a clean completion"
        );
        assert_eq!(uhci.frame_number(), frame);

        uhci.io_mut().set_fault(Some(Fault::Stall));
        let (completion, _) = run(&mut uhci, &mut [], 3);
        assert_eq!(completion.status, CompletionStatus::Stalled);
        let (frame, now) = (uhci.frame_number(), uhci.io_mut().now_us());
        HostController::submit(&mut uhci, &urb).expect("accepted");
        assert_ne!(
            uhci.frame_number(),
            frame,
            "the frame moved on before the reuse"
        );
        let waited = uhci.io_mut().now_us() - now;
        assert!((1..=1_000).contains(&waited), "waited {waited} µs");
        assert_eq!(
            run(&mut uhci, &mut [], 3).0.status,
            CompletionStatus::Completed
        );
    }
}
