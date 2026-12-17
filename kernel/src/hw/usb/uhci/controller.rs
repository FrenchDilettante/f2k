//! The [`HostController`] seam for the UHCI driver: the trait's operations over the register
//! machine in [`super`] — bring-up over the controller's frame list, the root-hub port
//! operations, control-transfer submission and completion, and the interrupt entry.

use super::*;
use crate::hw::usb::{Completion, HostController, InterruptEvent, PortStatus, Step, Urb, UrbError};

/// The data-toggle slot an endpoint's transfers track: the endpoint number in the low 4
/// bits, the direction (bit 7) in the fifth, so IN and OUT endpoints of one number toggle
/// independently.
const fn toggle_key(endpoint: u8) -> usize {
    (endpoint & 0x0F) as usize * 2 + (endpoint >> 7) as usize
}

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
            let key = toggle_key(urb.endpoint);
            transfer::build_bulk_chain(
                urb,
                tds,
                self.tds_bus,
                data,
                self.data_bus,
                self.toggles[key],
            )?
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
            let key = toggle_key(pending.endpoint);
            self.toggles[key] ^= transfer::bulk_packets(completion.transferred) & 1 == 1;
        }
        self.pending = None;
        Some(completion)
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
