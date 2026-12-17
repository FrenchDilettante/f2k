//! The [`HostController`] seam for the xHCI driver: transfer submission and completion over the
//! endpoint 0 rings, the intercepted SET_ADDRESS request, cancellation, and the interrupt entry.
//!
//! Submission maps the URB's address to a device slot — address 0 binds to the pending root-hub
//! port's slot ([`super::command`]), any other address to the slot the enumeration path assigned
//! it — and builds the control transfer's TD (setup, data, status TRBs) on the slot's endpoint 0
//! ring, copying an OUT data stage into the staging buffer first. The completion comes back
//! through the event ring: a short-packet event on the data TRB records the residual, and the
//! status TRB's event completes the transfer, copying an IN data stage back out of the staging
//! buffer into the caller's live buffer at each poll.
//!
//! SET_ADDRESS is the one request that never goes out on the bus: xHCI assigns addresses with
//! the address-device command, so the request is answered by re-addressing the slot (unblocking
//! the set-address request) and reported as a synthetic completion.
//!
//! Only endpoint 0 has a ring in this change; bulk and interrupt endpoints are later work
//! (configure-endpoint). Data toggles are sequenced by the controller for the control
//! endpoint, so the toggle resets are no-ops here. Cancellation stops the endpoint and moves
//! its dequeue pointer past the abandoned TRBs to where the producer continues.
//! The group splits into [`submit`] (submission, the SET_ADDRESS intercept and the control TD),
//! [`complete`] (the event ring and transfer completion) and [`cancel`] (cancellation); this file
//! wires the [`HostController`] trait and holds the test rig the group's tests share. The group is
//! impl-only — consumers reach it through the trait, not through item paths.
mod cancel;
mod complete;
mod submit;

use super::controller::Xhci;
use super::{Delay, Mmio, OP_USBSTS, STS_ACK};
use crate::hw::usb::{Completion, HostController, InterruptEvent, PortStatus, Step, Urb, UrbError};

impl<M: Mmio + Delay + Send> HostController for Xhci<'_, M> {
    /// The full bring-up over the controller's common buffer.
    fn bring_up(&mut self, report: &mut dyn FnMut(Step)) -> bool {
        Xhci::bring_up(self, report)
    }

    /// The host controller reset.
    fn reset(&mut self) -> bool {
        Xhci::reset(self)
    }

    /// The root hub's port count, from the capability registers.
    fn port_count(&self) -> u8 {
        self.geom.ports
    }

    /// The port's PORTSC, translated into the seam's flags.
    fn port_status(&mut self, port: u8) -> PortStatus {
        Xhci::port_status(self, port)
    }

    /// Power one root-hub port on or off.
    fn port_power(&mut self, port: u8, on: bool) {
        Xhci::port_power(self, port, on);
    }

    /// Reset one root-hub port, noting it as the port address-0 transfers bind to.
    fn port_reset(&mut self, port: u8) -> bool {
        let completed = Xhci::port_reset(self, port);
        if completed {
            self.note_port_reset(port);
        }
        completed
    }

    /// Enable or disable one root-hub port.
    fn port_enable(&mut self, port: u8, on: bool) {
        Xhci::port_enable(self, port, on);
    }

    /// Submit one transfer. Endpoint 0 runs as a control transfer on its slot's ring; any other
    /// endpoint is refused ([`UrbError::NotRunning`]) until later work (configure-endpoint)
    /// adds its ring. One transfer is outstanding at a time.
    fn submit(&mut self, urb: &Urb<'_>) -> Result<(), UrbError> {
        self.submit_urb(urb)
    }

    /// The next completed transfer, if one is done.
    fn poll_completion(&mut self, in_dest: &mut [u8]) -> Option<Completion> {
        self.poll(in_dest)
    }

    /// Abandon the outstanding transfer.
    fn cancel(&mut self) -> Option<Completion> {
        self.cancel_pending()
    }

    /// The register access's clock.
    fn delay_us(&mut self, microseconds: u32) {
        self.mmio.delay_us(microseconds);
    }

    /// The control endpoint's data toggles are sequenced by the controller, so there is no host
    /// toggle to reset; the bulk endpoints' toggle reset (the reset-endpoint command) arrives
    /// with the bulk-endpoint work.
    fn reset_toggle(&mut self, _address: u8, _endpoint: u8) {}

    /// As [`HostController::reset_toggle`], for every endpoint of the device.
    fn reset_device_toggles(&mut self, _address: u8) {}

    /// The interrupt entry: read USBSTS and acknowledge the interrupt bits that are
    /// write-1-to-clear. The event ring is drained thread-side by
    /// [`HostController::poll_completion`], which holds the live IN destination, so the entry
    /// leaves it alone; port changes are polled through [`HostController::port_status`] in this
    /// change.
    fn handle_interrupt(&mut self) -> InterruptEvent {
        let status = self.op_read(OP_USBSTS);
        if status & STS_ACK != 0 {
            self.op_write(OP_USBSTS, status & STS_ACK);
        }
        InterruptEvent {
            status,
            changed_ports: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use super::super::sim::{CommandLog, Sim, CAP_LENGTH};
    use super::super::{memory_bytes, SPEED_FULL, STS_HCH};
    use super::*;
    use crate::hw::usb::hub::{bring_up_ports, PortStep, PortsUp};
    use crate::hw::usb::r#enum::{
        enumerate_device,
        setup_packet,
        Descriptor,
        DeviceInfo,
        EnumStep,
        DESC_CONFIG,
        DESC_DEVICE,
        REQ_GET_DESCRIPTOR,
        REQ_SET_CONFIGURATION,
    };
    use crate::hw::usb::uhci::transfer::SETUP_BYTES;
    use crate::hw::usb::{wait, Transfer, Urb};

    const BUS: u64 = 0x0050_0000;

    /// The 8-byte device descriptor prefix the simulated device answers the first GET_DESCRIPTOR
    /// with (max packet 64).
    pub(crate) const DEVICE_8: [u8; 8] = [0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40];
    /// The full 18-byte device descriptor: vendor 0x1d6b, product 1, one configuration.
    const DEVICE_18: [u8; 18] = [
        0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40, 0x6B, 0x1D, 0x01, 0x00, 0x02, 0x03, 0x01,
        0x02, 0x00, 0x01,
    ];
    /// The 9-byte configuration descriptor header: 0x20 bytes total, one interface, value 1.
    const CONFIG_9: [u8; 9] = [0x09, 0x02, 0x20, 0x00, 0x01, 0x01, 0x00, 0x80, 0x32];

    /// A controller over a sim with its common buffer attached (leaked, like the target's).
    pub(crate) fn rig_raw<'a>(sim: &'a mut Sim) -> Xhci<'static, &'a mut Sim> {
        let geom = sim.geometry();
        let bytes = memory_bytes(&geom);
        let mut buf = vec![0u8; bytes].into_boxed_slice();
        sim.attach_memory(buf.as_mut_ptr(), BUS, buf.len());
        let mem: &'static mut [u8] = Box::leak(buf);
        Xhci::new(sim, geom, BUS, mem).expect("the buffer fits the layout")
    }

    /// A controller brought up over a fresh sim.
    pub(crate) fn rig<'a>(sim: &'a mut Sim) -> Xhci<'static, &'a mut Sim> {
        let mut xhci = rig_raw(sim);
        assert!(HostController::bring_up(&mut xhci, &mut |_| {}));
        xhci
    }

    /// A rig with a full-speed device plugged into port 1, powered and reset.
    pub(crate) fn plugged_rig<'a>(sim: &'a mut Sim) -> Xhci<'static, &'a mut Sim> {
        plugged_rig_speed(sim, SPEED_FULL)
    }

    /// A rig with a device at the speed id `speed` plugged into port 1, powered and reset.
    pub(crate) fn plugged_rig_speed<'a>(sim: &'a mut Sim, speed: u8) -> Xhci<'static, &'a mut Sim> {
        sim.plug(1, speed);
        let mut xhci = rig(sim);
        HostController::port_power(&mut xhci, 1, true);
        assert!(HostController::port_reset(&mut xhci, 1));
        HostController::port_enable(&mut xhci, 1, true);
        xhci
    }

    /// The SETUP packet of a GET_DESCRIPTOR request for `desc`, `len` bytes.
    pub(crate) fn get_descriptor(desc: u16, len: u16) -> [u8; 8] {
        setup_packet(0x80, REQ_GET_DESCRIPTOR, desc << 8, 0, len)
    }

    /// Run one GET_DESCRIPTOR(device) control read of `len` bytes at the default address through
    /// the wait path, with `timeout_us` as the bound: the completion and the bytes the data stage
    /// copied back.
    pub(crate) fn read_device_descriptor(
        xhci: &mut Xhci<'_, &mut Sim>,
        len: usize,
        timeout_us: u32,
    ) -> (Completion, Vec<u8>) {
        let mut buffer = vec![0u8; SETUP_BYTES + len];
        buffer[..SETUP_BYTES].copy_from_slice(&get_descriptor(DESC_DEVICE, len as u16));
        {
            let urb = Urb {
                address: 0,
                endpoint: 0x80,
                transfer: Transfer::In(&mut buffer[..]),
            };
            wait::submit(xhci, &urb).expect("the submission is accepted");
        }
        let mut pump = |_: &mut Xhci<'_, &mut Sim>| {};
        let completion =
            wait::await_completion(xhci, &mut buffer[SETUP_BYTES..], timeout_us, &mut pump);
        (completion, buffer[SETUP_BYTES..].to_vec())
    }

    /// The whole enumeration path over the seam: the hub driver's port bring-up resets the
    /// port, the enumeration's requests run over endpoint 0's ring — the SET_ADDRESS answered
    /// by an address-device command instead of bus traffic — and the device's descriptor
    /// answers are copied back into the caller's buffers.
    #[test]
    fn enumeration_runs_end_to_end_over_the_seam() {
        let mut sim = Sim::new();
        sim.plug(1, SPEED_FULL);
        sim.queue_response(&DEVICE_8);
        sim.queue_response(&DEVICE_18);
        sim.queue_response(&CONFIG_9);
        let mut xhci = rig(&mut sim);

        let mut port_steps: Vec<PortStep> = Vec::new();
        let mut steps: Vec<EnumStep> = Vec::new();
        let mut info: Option<DeviceInfo> = None;
        let mut enumerate = |hc: &mut Xhci<'_, &mut Sim>, port: u8| -> bool {
            let mut report = |step: EnumStep| steps.push(step);
            let mut pump = |_: &mut Xhci<'_, &mut Sim>| {};
            match enumerate_device(hc, port, 7, &mut report, &mut pump) {
                Ok(device) => {
                    info = Some(device);
                    true
                }
                Err(_) => false,
            }
        };
        let up = bring_up_ports(&mut xhci, &mut |step| port_steps.push(step), &mut enumerate);

        assert_eq!(
            up,
            PortsUp {
                ports: 8,
                connected: 1
            }
        );
        assert!(port_steps.contains(&PortStep::Connected {
            port: 1,
            low_speed: false
        }));
        assert!(port_steps.contains(&PortStep::Reset {
            port: 1,
            completed: true
        }));
        assert!(port_steps.contains(&PortStep::Enabled {
            port: 1,
            enabled: true
        }));
        assert!(!port_steps.contains(&PortStep::Disabled { port: 1 }));

        // The device enumerated at address 7 with its descriptor's fields.
        let info = info.expect("the device enumerated");
        assert_eq!(info.port, 1);
        assert_eq!(info.address, 7);
        assert_eq!(info.class, 0);
        assert_eq!(info.max_packet0, 64);
        assert_eq!(info.vendor, 0x1d6b);
        assert_eq!(info.product, 1);
        assert_eq!(info.configurations, 1);
        assert_eq!(info.config_value, 1);
        assert_eq!(info.config_total_len, 0x20);

        // The steps, in sequence.
        assert_eq!(
            steps,
            [
                EnumStep::GetDescriptor {
                    address: 0,
                    desc: Descriptor::Device,
                    requested: 8,
                    received: 8
                },
                EnumStep::SetAddress { from: 0, to: 7 },
                EnumStep::GetDescriptor {
                    address: 7,
                    desc: Descriptor::Device,
                    requested: 18,
                    received: 18
                },
                EnumStep::Device {
                    address: 7,
                    class: 0,
                    max_packet: 64,
                    vendor: 0x1d6b,
                    product: 1,
                    configurations: 1
                },
                EnumStep::GetDescriptor {
                    address: 7,
                    desc: Descriptor::Config,
                    requested: 9,
                    received: 9
                },
                EnumStep::Config {
                    address: 7,
                    total_len: 0x20,
                    interfaces: 1,
                    value: 1
                },
                EnumStep::SetConfiguration {
                    address: 7,
                    value: 1
                },
            ]
        );

        // The commands: the slot enabled and addressed with the set-address request blocked
        // for the first descriptor read (max packet 8 until the descriptor answers), then
        // re-addressed with the request unblocked and the learned max packet.
        assert_eq!(
            xhci.mmio.command_log(),
            [
                CommandLog::EnableSlot { slot: 1 },
                CommandLog::AddressDevice {
                    slot: 1,
                    bsr: true,
                    port: 1,
                    speed: SPEED_FULL,
                    max_packet: 8,
                    wire_address: 0
                },
                CommandLog::AddressDevice {
                    slot: 1,
                    bsr: false,
                    port: 1,
                    speed: SPEED_FULL,
                    max_packet: 64,
                    wire_address: 1
                },
            ]
        );
        // The wire saw the four requests that are not SET_ADDRESS, in order, and no OUT data.
        assert_eq!(
            xhci.mmio.setups(),
            [
                get_descriptor(DESC_DEVICE, 8),
                get_descriptor(DESC_DEVICE, 18),
                get_descriptor(DESC_CONFIG, 9),
                setup_packet(0x00, REQ_SET_CONFIGURATION, 1, 0, 0),
            ]
        );
        assert!(xhci.mmio.out_data().is_empty());
        // The slot maps the enumeration's address to the controller's wire address.
        assert_eq!(xhci.slots[0].id, 1);
        assert_eq!(xhci.slots[0].wire_address, 1);
        assert_eq!(xhci.slots[0].enum_address, 7);
        assert_eq!(xhci.slots[0].max_packet0, 64);
    }

    /// The interrupt entry acknowledges the status bits that are write-1-to-clear and reports
    /// the status it read; the event ring is left to the thread-side poll.
    #[test]
    fn the_interrupt_entry_acknowledges_the_status_bits() {
        let mut sim = Sim::new();
        let mut xhci = rig(&mut sim);
        xhci.mmio.set_reg(
            CAP_LENGTH + super::super::OP_USBSTS,
            STS_HCH | super::super::STS_ACK,
        );
        let event = HostController::handle_interrupt(&mut xhci);
        assert_eq!(event.status, STS_HCH | super::super::STS_ACK);
        assert_eq!(event.changed_ports, 0);
        assert_eq!(
            xhci.mmio.reg(CAP_LENGTH + super::super::OP_USBSTS) & super::super::STS_ACK,
            0,
            "the acknowledge bits cleared"
        );
    }
}
