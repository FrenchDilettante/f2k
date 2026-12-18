//! The [`HostController`] seam for the xHCI driver: transfer submission and completion over the
//! endpoint rings, the intercepted SET_ADDRESS request, cancellation, and the interrupt entry.
//!
//! Submission maps the URB's address to a device slot — address 0 binds to the pending root-hub
//! port's slot ([`super::command`]), any other address to the slot the enumeration path assigned
//! it. A control transfer's TD (setup, data, status TRBs) goes on the slot's endpoint 0 ring; a
//! bulk transfer's single normal TRB goes on its endpoint's own ring, the endpoint configured
//! from its sniffed descriptor on its first transfer (the configure-endpoint command). Interrupt
//! endpoints are refused at submission until the interrupt work lands (their polling interval is
//! not programmed yet).
//! An OUT data stage is copied into the staging buffer first. The completion comes back through
//! the event ring: a control transfer's short-packet event on the data TRB records the residual
//! and its status TRB's event completes it; a bulk transfer's normal TRB event completes it, a
//! short packet ending an IN transfer with the bytes actually moved. An IN data stage is copied
//! back out of the staging buffer into the caller's live buffer at each poll.
//!
//! SET_ADDRESS is the one request that never goes out on the bus: xHCI assigns addresses with
//! the address-device command, so the request is answered by re-addressing the slot (unblocking
//! the set-address request) and reported as a synthetic completion.
//!
//! Data toggles are sequenced by the controller, so the toggle resets have no register to
//! clear: an endpoint whose toggle may be out of step with the device's (a transfer cancelled
//! mid-flight) is re-configured (the configure-endpoint command's drop and add force DATA0),
//! while an endpoint already in step needs nothing. Cancellation stops the endpoint and moves
//! its dequeue pointer past the abandoned TRBs to where the producer continues.
//! The group splits into [`submit`] (submission, the SET_ADDRESS intercept and the TDs),
//! [`complete`] (the event ring and transfer completion) and [`cancel`] (cancellation); this file
//! wires the [`HostController`] trait and holds the test rig the group's tests share. The group is
//! impl-only — consumers reach it through the trait, not through item paths.
mod cancel;
mod complete;
mod submit;

use super::controller::Xhci;
use super::sniff::SniffedEndpoint;
use super::{Delay, Mmio, EP_RINGS, OP_USBSTS, STS_ACK};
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
    /// endpoint runs as a single normal TRB on its own ring, the endpoint configured from its
    /// sniffed descriptor on its first transfer. One transfer is outstanding at a time.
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

    /// Return one endpoint's data toggle to DATA0 on the host side. The controller sequences the
    /// toggles itself, so there is no host register to clear: an endpoint whose toggle may be out
    /// of step with the device's (a transfer was cancelled mid-flight) is re-configured — the
    /// configure-endpoint command's drop and add re-initialize the endpoint, toggle to DATA0 —
    /// while an endpoint already in step (configured, or recovered from a stall by a reset
    /// endpoint command) needs nothing.
    fn reset_toggle(&mut self, address: u8, endpoint: u8) {
        let Some(index) = self.find_slot(address) else {
            return;
        };
        let dci = super::dci_of(endpoint);
        if dci < 2 || usize::from(dci) > EP_RINGS + 1 {
            return;
        }
        let ep = self.slots[index].eps[usize::from(dci - 2)];
        if ep.address != endpoint || ep.stale || !ep.toggle_unknown {
            return;
        }
        let sniffed = SniffedEndpoint {
            address: ep.address,
            kind: ep.kind,
            max_packet: ep.max_packet,
        };
        let _ = self.configure_endpoint(index, dci, sniffed, true);
    }

    /// As [`HostController::reset_toggle`], for every configured endpoint of the device.
    fn reset_device_toggles(&mut self, address: u8) {
        let Some(index) = self.find_slot(address) else {
            return;
        };
        for ring_index in 0..EP_RINGS {
            let ep = self.slots[index].eps[ring_index];
            if ep.address == 0 || ep.stale || !ep.toggle_unknown {
                continue;
            }
            let sniffed = SniffedEndpoint {
                address: ep.address,
                kind: ep.kind,
                max_packet: ep.max_packet,
            };
            let _ = self.configure_endpoint(index, ring_index as u8 + 2, sniffed, true);
        }
    }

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
    use super::super::sniff::fixtures::{HID_CONFIG, MSC_CONFIG};
    use super::super::sniff::KIND_INTERRUPT;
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
    use crate::hw::usb::{wait, CompletionStatus, Transfer, Urb, UrbError};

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

    // --- The bulk endpoints ------------------------------------------------------------------

    /// Run one control transfer through the wait path: the completion and the data bytes.
    fn control(
        xhci: &mut Xhci<'_, &mut Sim>,
        address: u8,
        setup: [u8; 8],
        len: usize,
        data_in: bool,
    ) -> (Completion, Vec<u8>) {
        let mut buffer = vec![0u8; SETUP_BYTES + len];
        buffer[..SETUP_BYTES].copy_from_slice(&setup);
        {
            let urb = Urb {
                address,
                endpoint: if data_in { 0x80 } else { 0x00 },
                transfer: if data_in {
                    Transfer::In(&mut buffer[..])
                } else {
                    Transfer::Out(&buffer[..])
                },
            };
            wait::submit(xhci, &urb).expect("the submission is accepted");
        }
        let mut pump = |_: &mut Xhci<'_, &mut Sim>| {};
        let completion = wait::await_completion(
            xhci,
            &mut buffer[SETUP_BYTES..],
            wait::CONTROL_TIMEOUT_US,
            &mut pump,
        );
        (completion, buffer[SETUP_BYTES..].to_vec())
    }

    /// Run one bulk transfer through the wait path: the completion and the IN bytes.
    fn bulk(
        xhci: &mut Xhci<'_, &mut Sim>,
        address: u8,
        endpoint: u8,
        out: &[u8],
        in_len: usize,
    ) -> (Completion, Vec<u8>) {
        let data_in = in_len > 0;
        let mut buffer = vec![0u8; if data_in { in_len } else { out.len() }];
        if !data_in {
            buffer.copy_from_slice(out);
        }
        {
            let urb = Urb {
                address,
                endpoint,
                transfer: if data_in {
                    Transfer::In(&mut buffer[..])
                } else {
                    Transfer::Out(&buffer[..])
                },
            };
            wait::submit(xhci, &urb).expect("the submission is accepted");
        }
        let mut pump = |_: &mut Xhci<'_, &mut Sim>| {};
        let completion = wait::await_completion(
            xhci,
            if data_in { &mut buffer[..] } else { &mut [] },
            wait::BULK_TIMEOUT_US,
            &mut pump,
        );
        (completion, buffer)
    }

    /// A rig with a device enumerated at address 7 and its full configuration descriptor read
    /// by the class driver (the sniff): the MSC interface with its bulk endpoint pair.
    fn msc_rig(sim: &mut Sim) -> (Xhci<'static, &mut Sim>, crate::hw::usb::msc::MscInterface) {
        sim.plug(1, SPEED_FULL);
        sim.queue_response(&DEVICE_8);
        sim.queue_response(&DEVICE_18);
        sim.queue_response(&CONFIG_9);
        sim.queue_response(&MSC_CONFIG);
        let mut xhci = plugged_rig(sim);
        // GET_DESCRIPTOR(device) 8 at the default address: binds the slot.
        let (completion, _) = control(&mut xhci, 0, get_descriptor(DESC_DEVICE, 8), 8, true);
        assert_eq!(completion.status, CompletionStatus::Completed);
        // SET_ADDRESS 7, answered by the address-device command.
        let setup = setup_packet(0x00, crate::hw::usb::r#enum::REQ_SET_ADDRESS, 7, 0, 0);
        let (completion, _) = control(&mut xhci, 0, setup, 0, false);
        assert_eq!(completion.status, CompletionStatus::Completed);
        // The descriptor reads and SET_CONFIGURATION 1, at address 7.
        let (completion, _) = control(&mut xhci, 7, get_descriptor(DESC_DEVICE, 18), 18, true);
        assert_eq!(completion.status, CompletionStatus::Completed);
        let (completion, _) = control(&mut xhci, 7, get_descriptor(DESC_CONFIG, 9), 9, true);
        assert_eq!(completion.status, CompletionStatus::Completed);
        let setup = setup_packet(0x00, REQ_SET_CONFIGURATION, 1, 0, 0);
        let (completion, _) = control(&mut xhci, 7, setup, 0, false);
        assert_eq!(completion.status, CompletionStatus::Completed);
        // The class driver's full configuration-descriptor read: the sniff.
        let interface = crate::hw::usb::msc::find_interface(&mut xhci, 7, 0x2C, &mut |_| {})
            .expect("the MSC interface");
        (xhci, interface)
    }

    /// The bulk chain over the seam: the class driver's configuration read sniffs the endpoint
    /// descriptors, the first transfer on each endpoint configures it (the configure-endpoint
    /// command), and the transfers run on the endpoints' own rings — the OUT data recorded, the
    /// IN data copied back.
    #[test]
    fn bulk_transfers_run_over_the_configured_endpoints() {
        let mut sim = Sim::new();
        let (mut xhci, interface) = msc_rig(&mut sim);
        assert_eq!(interface.ep_out, 0x01);
        assert_eq!(interface.ep_in, 0x82);
        // The sniff recorded both endpoint descriptors; no endpoint is configured yet.
        assert_eq!(xhci.slots[0].sniffed_count, 2);
        assert!(xhci.slots[0].eps.iter().all(|ep| ep.address == 0));

        // The first bulk OUT (a CBW): the endpoint is configured, then the transfer runs.
        let cbw = [0x43u8; 31];
        let commands_before = xhci.mmio.command_log().len();
        let (completion, _) = bulk(&mut xhci, 7, interface.ep_out, &cbw, 0);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 31);
        assert_eq!(xhci.mmio.bulk_out(), &cbw);
        let dci_out = super::super::dci_of(interface.ep_out);
        assert!(matches!(
            xhci.mmio.command_log()[commands_before],
            CommandLog::ConfigureEndpoint {
                slot: 1,
                drop: 0,
                add
            } if add == super::super::context::ADD_SLOT | (1 << dci_out)
        ));
        assert_eq!(xhci.slots[0].eps[usize::from(dci_out - 2)].address, 0x01);

        // The first bulk IN (a CSW answer): the IN endpoint is configured, the answer copied
        // back.
        let csw = [0x53u8; 13];
        xhci.mmio.queue_bulk_response(&csw);
        let commands_before = xhci.mmio.command_log().len();
        let (completion, data) = bulk(&mut xhci, 7, interface.ep_in, &[], 13);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 13);
        assert_eq!(data, csw);
        let dci_in = super::super::dci_of(interface.ep_in);
        assert!(matches!(
            xhci.mmio.command_log()[commands_before],
            CommandLog::ConfigureEndpoint {
                slot: 1,
                drop: 0,
                add
            } if add == super::super::context::ADD_SLOT | (1 << dci_in)
        ));

        // A second transfer on the configured endpoint needs no new command.
        let commands_before = xhci.mmio.command_log().len();
        let (completion, _) = bulk(&mut xhci, 7, interface.ep_out, &cbw, 0);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(xhci.mmio.command_log().len(), commands_before);
    }

    /// A short bulk IN answer completes the transfer with the bytes actually moved.
    #[test]
    fn a_short_bulk_in_answer_reports_the_bytes_actually_moved() {
        let mut sim = Sim::new();
        let (mut xhci, interface) = msc_rig(&mut sim);
        xhci.mmio.queue_bulk_response(&[0x53u8; 13]);
        let (completion, data) = bulk(&mut xhci, 7, interface.ep_in, &[], 64);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 13);
        assert_eq!(&data[..13], &[0x53u8; 13]);
    }

    /// The bulk refusals: an endpoint no descriptor named, an empty transfer, an oversized
    /// one, the default address, and an address no slot holds.
    #[test]
    fn the_bulk_refusals_are_reported() {
        let mut sim = Sim::new();
        let (mut xhci, interface) = msc_rig(&mut sim);
        let mut buffer = [0u8; 64];
        // An interrupt endpoint is refused until the interrupt work lands, even though the
        // sniff recorded its descriptor: read a HID keyboard's configuration descriptor through
        // the control path (the sniff records its interrupt-IN endpoint), then submit to it.
        {
            xhci.mmio.queue_response(&HID_CONFIG);
            let (completion, _) = control(&mut xhci, 7, get_descriptor(DESC_CONFIG, 25), 25, true);
            assert_eq!(completion.status, CompletionStatus::Completed);
            let slot = &xhci.slots[0];
            assert!(
                slot.sniffed[..slot.sniffed_count]
                    .iter()
                    .any(|ep| ep.address == 0x81 && ep.kind == KIND_INTERRUPT),
                "the sniff recorded the interrupt endpoint"
            );
            let commands_before = xhci.mmio.command_log().len();
            let urb = Urb {
                address: 7,
                endpoint: 0x81,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::NotRunning)
            );
            assert_eq!(
                xhci.mmio.command_log().len(),
                commands_before,
                "no configure-endpoint command was issued for the refused endpoint"
            );
        }
        // An endpoint no sniffed descriptor named.
        {
            let urb = Urb {
                address: 7,
                endpoint: 0x03,
                transfer: Transfer::In(&mut buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::NotRunning)
            );
        }
        // An empty bulk transfer is malformed.
        {
            let urb = Urb {
                address: 7,
                endpoint: interface.ep_out,
                transfer: Transfer::Out(&[]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::Invalid)
            );
        }
        // A transfer larger than the staging buffer.
        {
            let mut big = vec![0u8; super::super::STAGING_BYTES + 1];
            let urb = Urb {
                address: 7,
                endpoint: interface.ep_in,
                transfer: Transfer::In(&mut big[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::TooLarge)
            );
        }
        // The default address has no slot to bind to.
        {
            let urb = Urb {
                address: 0,
                endpoint: interface.ep_out,
                transfer: Transfer::Out(&buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::NotEnabled)
            );
        }
        // An address no slot holds.
        {
            let urb = Urb {
                address: 9,
                endpoint: interface.ep_out,
                transfer: Transfer::Out(&buffer[..]),
            };
            assert_eq!(
                HostController::submit(&mut xhci, &urb),
                Err(UrbError::NotEnabled)
            );
        }
    }

    /// A stalled bulk transfer reports the stall and recovers the endpoint (reset endpoint,
    /// set dequeue at the endpoint's own DCI), so the next transfer on it completes.
    #[test]
    fn a_stalled_bulk_transfer_recovers_the_endpoint() {
        let mut sim = Sim::new();
        let (mut xhci, interface) = msc_rig(&mut sim);
        let dci_out = super::super::dci_of(interface.ep_out);
        let cbw = [0x43u8; 31];
        xhci.mmio.set_bulk_stall(true);
        let (completion, _) = bulk(&mut xhci, 7, interface.ep_out, &cbw, 0);
        assert_eq!(completion.status, CompletionStatus::Stalled);
        let log = xhci.mmio.command_log();
        assert!(log.contains(&CommandLog::ResetEndpoint {
            slot: 1,
            epid: dci_out,
        }));
        assert!(matches!(
            log.last(),
            Some(CommandLog::SetDequeue {
                slot: 1,
                epid,
                ..
            }) if *epid == dci_out
        ));
        assert!(!xhci.slots[0].eps[usize::from(dci_out - 2)].stale);

        // The next transfer on the same endpoint completes.
        xhci.mmio.set_bulk_stall(false);
        let (completion, _) = bulk(&mut xhci, 7, interface.ep_out, &cbw, 0);
        assert_eq!(completion.status, CompletionStatus::Completed);
    }

    /// A bulk transfer whose device NAKs forever times out; the cancel stops the endpoint and
    /// marks its toggle unknown, and the toggle reset re-configures the endpoint (drop and
    /// add), forcing both sides back to DATA0.
    #[test]
    fn a_naked_bulk_transfer_times_out_and_the_toggle_reset_reconfigures() {
        let mut sim = Sim::new();
        let (mut xhci, interface) = msc_rig(&mut sim);
        let dci_in = super::super::dci_of(interface.ep_in);
        // No bulk response queued: the device NAKs forever.
        let (completion, _) = bulk(&mut xhci, 7, interface.ep_in, &[], 13);
        assert_eq!(completion.status, CompletionStatus::TimedOut);
        let log = xhci.mmio.command_log();
        assert!(log.contains(&CommandLog::StopEndpoint {
            slot: 1,
            epid: dci_in,
        }));
        assert!(matches!(
            log.last(),
            Some(CommandLog::SetDequeue {
                slot: 1,
                epid,
                ..
            }) if *epid == dci_in
        ));
        assert!(xhci.slots[0].eps[usize::from(dci_in - 2)].toggle_unknown);

        // The toggle reset (after the transport's clear-halt): the endpoint is re-configured
        // with its drop and add flags, and the toggle is in step again.
        let commands_before = xhci.mmio.command_log().len();
        HostController::reset_toggle(&mut xhci, 7, interface.ep_in);
        assert!(matches!(
            xhci.mmio.command_log()[commands_before],
            CommandLog::ConfigureEndpoint {
                slot: 1,
                drop,
                add
            } if drop == 1 << dci_in && add == super::super::context::ADD_SLOT | (1 << dci_in)
        ));
        assert!(!xhci.slots[0].eps[usize::from(dci_in - 2)].toggle_unknown);

        // The endpoint takes transfers again.
        xhci.mmio.queue_bulk_response(&[0x53u8; 13]);
        let (completion, data) = bulk(&mut xhci, 7, interface.ep_in, &[], 13);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(data, [0x53u8; 13]);
    }
}
