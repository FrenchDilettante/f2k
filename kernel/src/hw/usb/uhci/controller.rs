//! The [`HostController`] seam for the UHCI driver: the trait's operations over the register
//! machine in [`super`] — bring-up over the controller's frame list, the root-hub port
//! operations, control-transfer submission and completion, and the interrupt entry.

use super::*;
use crate::hw::usb::{Completion, HostController, InterruptEvent, PortStatus, Step, Urb, UrbError};

// --- The HostController seam ---------------------------------------------------------------------

impl<IO: Io + Send> HostController for Uhci<'_, IO> {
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

    fn port_status(&mut self, port: u8) -> PortStatus {
        PortStatus::from_raw(self.read_portsc(port))
    }

    /// Power a port on or off: the power bit set or cleared, the change bits written 0 (a 1 would
    /// acknowledge them) and the rest of the register preserved.
    fn port_power(&mut self, port: u8, on: bool) {
        let status = self.read_portsc(port);
        let mut value = status & !PORT_CHANGE_BITS & !PORT_POWER;
        if on {
            value |= PORT_POWER;
        }
        self.write_portsc(port, value);
    }

    /// Reset a port: the reset bit set (the port kept powered, the change bits written 0),
    /// polled until the controller clears the bit when the reset completes. False when it
    /// never completes.
    fn port_reset(&mut self, port: u8) -> bool {
        let status = self.read_portsc(port);
        self.write_portsc(port, status & !PORT_CHANGE_BITS | PORT_RESET);
        for _ in 0..RESET_POLLS {
            if self.read_portsc(port) & PORT_RESET == 0 {
                return true;
            }
        }
        false
    }

    /// Enable or disable a port: the enable bit set or cleared, the change bits written 0 and
    /// the rest of the register preserved.
    fn port_enable(&mut self, port: u8, on: bool) {
        let status = self.read_portsc(port);
        let mut value = status & !PORT_CHANGE_BITS & !PORT_ENABLED;
        if on {
            value |= PORT_ENABLED;
        }
        self.write_portsc(port, value);
    }

    /// Submit one transfer: endpoint 0 as a control transfer (its SETUP/DATA/STATUS TD
    /// chain, [`transfer::build_control_chain`]), any other endpoint as a bulk one (its data
    /// TD chain, [`transfer::build_bulk_chain`], starting at the endpoint's tracked data
    /// toggle). The chain is built in the schedule's common buffer and linked into the frame
    /// list at the current frame. The completion comes back through
    /// [`HostController::poll_completion`]. One transfer is outstanding at a time; a second
    /// submit while one is pending, and a controller built without a schedule, are refused
    /// with [`UrbError::Unsupported`].
    fn submit(&mut self, urb: &Urb<'_>) -> Result<(), UrbError> {
        if self.pending.is_some() {
            return Err(UrbError::Unsupported);
        }
        // Link at the next frame, not the current one: the controller may already be past the
        // current frame's entry, and the 1024-entry frame list wraps only about once per
        // second, so the current frame's entry might not be walked again within the poll
        // bound. The next frame's entry is walked within a millisecond.
        let frame = (usize::from(self.frame_number()) + 1) % FRAME_LIST_ENTRIES;
        if self.tds.is_none() || self.data.is_none() || self.frame_list.is_none() {
            return Err(UrbError::Unsupported);
        }
        let tds = self.tds.as_deref_mut().expect("checked above");
        let data = self.data.as_deref_mut().expect("checked above");
        let mut built = if transfer::is_control(urb) {
            transfer::build_control_chain(urb, tds, self.tds_bus, data, self.data_bus)?
        } else {
            let toggle = self.toggles.get(urb.address, urb.endpoint);
            transfer::build_bulk_chain(urb, tds, self.tds_bus, data, self.data_bus, toggle)?
        };
        built.frame = frame;
        transfer::link(
            self.frame_list.as_deref_mut().expect("checked above"),
            self.tds_bus,
            &mut built,
        );
        self.pending = Some(built);
        Ok(())
    }

    /// The next completed transfer, if the outstanding one's chain is done: the chain's last
    /// TD retired, or any TD in the chain retired with an error bit
    /// ([`transfer::completion`]). A completed IN transfer's data stage is copied back into
    /// `in_dest` ([`transfer::copy_back_in`]) — the caller hands the live URB data-stage slice
    /// at each poll, so no destination is stored in the controller to go stale. The chain is
    /// unlinked from the frame list, a bulk endpoint's data toggle advances by the packets
    /// that moved, and the completion is reported exactly once.
    fn poll_completion(&mut self, in_dest: &mut [u8]) -> Option<Completion> {
        let pending = *self.pending.as_ref()?;
        let tds = self.tds.as_deref()?;
        let completion = transfer::completion(tds, &pending)?;
        if let Some(data) = self.data.as_deref() {
            transfer::copy_back_in(data, &pending, &completion, in_dest);
        }
        if let Some(frame_list) = self.frame_list.as_deref_mut() {
            transfer::unlink(frame_list, &pending);
        }
        if pending.bulk {
            let packets = transfer::bulk_packets(completion.transferred);
            self.toggles
                .advance(pending.address, pending.endpoint, packets);
        }
        self.pending = None;
        Some(completion)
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
            let port_status = self.read_portsc(port);
            if port_status & PORT_CHANGE_BITS != 0 {
                // Write the register back as read: the change bits go out as 1 (clearing them)
                // and the rest is preserved.
                self.write_portsc(port, port_status);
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
    use super::super::sim::Sim;
    use super::*;
    use crate::hw::usb::Transfer;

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
        let data1 = uhci.io_mut().td(0).token & td::TOKEN_TOGGLE != 0;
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
}
