//! The poller's host-testable core: the claimed devices' table, the once-guard that starts the
//! poller thread exactly once, and one controller's pass of the poller ([`step`]).
//!
//! The controller runs one transfer at a time, so the poller keeps **one** interrupt-IN poll
//! outstanding per controller and round-robins across that controller's claimed devices: a pass
//! harvests the outstanding poll's completion (if it came), then arms the next device's poll —
//! a second device's submit never finds the controller busy with the first one's poll, and a
//! completion is never harvested while another device's poll is the outstanding one.
//!
//! A poll that ends without a report recovers the endpoint first ([`recover`]): a stall or an
//! error completion, or a poll cancelled out from under us between passes (detected by
//! [`HostController::cancel`] returning None), gets CLEAR_FEATURE(ENDPOINT_HALT) to the device
//! and then the host-side [`HostController::reset_toggle`], and only then is the next poll
//! armed, so a halted endpoint cannot spin the poller. A poll that is merely NAKed when the pass
//! retires it (cancel returns Some: nothing moved, no halt happened) is simply re-armed.

use core::sync::atomic::{AtomicBool, Ordering};

use super::super::{wait, Completion, CompletionStatus, HostController, Transfer, Urb};
use super::{clear_halt, HidDevice, REPORT_BYTES};

/// How many HID devices the table holds (one per enumerated HID interface, in discovery
/// order).
pub const MAX_HID_DEVICES: usize = 4;

// The table's slots are a literal in its const constructor.
const _: () = assert!(MAX_HID_DEVICES == 4);

/// The claimed HID devices. Filled at boot, single-threaded, during the enumeration — each slot
/// written once, while empty — and only read once the poller thread has started, which happens
/// after the boot's whole PCI probing is done ([`mark_poller_started`]): write-once at boot,
/// read-only afterwards, so no lock is needed past the boot.
pub struct DeviceTable {
    slots: [Option<HidDevice>; MAX_HID_DEVICES],
}

impl DeviceTable {
    /// An empty table.
    pub const fn new() -> Self {
        DeviceTable {
            slots: [None, None, None, None],
        }
    }

    /// Claim the first empty slot for `device`: its index, or None when the table is full.
    pub fn claim(&mut self, device: HidDevice) -> Option<usize> {
        let slot = self.slots.iter().position(|slot| slot.is_none())?;
        self.slots[slot] = Some(device);
        Some(slot)
    }

    /// Whether any device is claimed.
    pub fn claimed(&self) -> bool {
        self.slots.iter().any(Option::is_some)
    }

    /// The claimed devices, in claim order.
    pub fn iter(&self) -> impl Iterator<Item = &HidDevice> {
        self.slots.iter().flatten()
    }

    /// The claimed device in `slot`.
    pub fn get_mut(&mut self, slot: usize) -> Option<&mut HidDevice> {
        self.slots.get_mut(slot)?.as_mut()
    }
}

/// The poller thread's once-guard: [`mark_poller_started`] answers true exactly once, so a second
/// call of the starter (two UHCI functions, say) cannot start a second thread over the first
/// one's stack.
static POLLER_STARTED: AtomicBool = AtomicBool::new(false);

/// Mark the poller started: true for exactly the first call, false after. Called only after the
/// boot's whole enumeration is done, so the device table's boot-time writes are all complete
/// before the poller reads it.
pub(crate) fn mark_poller_started() -> bool {
    !POLLER_STARTED.swap(true, Ordering::AcqRel)
}

/// One controller's poll state, kept across the poller's passes.
#[derive(Clone, Copy, Debug)]
pub struct ControllerState {
    /// The next device to arm, as a position among the controller's claimed devices in claim
    /// order (round-robin cursor).
    next: usize,
    /// The claimed-device slot whose interrupt-IN poll is outstanding — at most one per
    /// controller at any time.
    outstanding: Option<usize>,
}

impl ControllerState {
    /// Fresh state: nothing outstanding, the first claimed device next.
    pub const fn new() -> Self {
        ControllerState {
            next: 0,
            outstanding: None,
        }
    }
}

/// One controller's pass of the poller, under the controller's registry slot lock (so anything
/// outstanding on it is ours): harvest the outstanding poll's completion if it came, then arm
/// the next device's interrupt-IN poll, round-robin. The arrived report — the claimed slot, the
/// report bytes, their length — comes back to be handled outside the lock; None when nothing
/// arrived this pass.
pub(crate) fn step<HC: HostController + ?Sized>(
    controller: &mut HC,
    table: &mut DeviceTable,
    controller_index: usize,
    state: &mut ControllerState,
) -> Option<(usize, [u8; REPORT_BYTES], usize)> {
    // This controller's claimed devices, in claim order.
    let mut slots = [0usize; MAX_HID_DEVICES];
    let mut count = 0;
    for (slot, device) in table.slots.iter().enumerate() {
        if device
            .as_ref()
            .is_some_and(|device| device.controller_index == controller_index)
        {
            slots[count] = slot;
            count += 1;
        }
    }
    let mut arrived = None;
    if let Some(slot) = state.outstanding {
        let device = table
            .get_mut(slot)
            .expect("the outstanding poll's device is claimed");
        let mut report = [0u8; REPORT_BYTES];
        let mut completion = controller.poll_completion(&mut report);
        if completion.is_none() && controller.cancel().is_none() {
            // The cancel found nothing outstanding: either another slice's submit took the
            // controller between passes (an orphan-cancel), or the controller retired our poll
            // on its own in the window between the poll and the cancel. Re-poll once: a
            // completion that arrived in that window is harvested; only a still-empty poll is
            // an orphan-cancel, and only that is recovered before re-arming.
            completion = controller.poll_completion(&mut report);
            if completion.is_none() {
                recover(controller, device);
            }
        }
        // A Some from the cancel means our own poll was still on the controller, merely NAKed:
        // nothing moved, no halt happened, so there is nothing to recover — just re-arm below.
        state.outstanding = None;
        if let Some(completion) = completion {
            if let Some((report, len)) = consume(controller, device, report, completion) {
                arrived = Some((slot, report, len));
            }
        }
    }
    // Arm the next device's poll (round-robin), now that the controller is free.
    if count > 0 {
        let slot = slots[state.next % count];
        state.next = (state.next + 1) % count;
        let device = table.get_mut(slot).expect("the armed device is claimed");
        let len = (device.max_packet as usize).min(REPORT_BYTES);
        let urb = Urb {
            address: device.address,
            endpoint: device.endpoint,
            transfer: Transfer::In(&mut device.report[..len]),
        };
        if wait::submit(controller, &urb).is_ok() {
            state.outstanding = Some(slot);
        }
    }
    arrived
}

/// Consume one completion of the outstanding poll of `device`: harvest the report if it is this
/// device's and cleanly completed, recover the endpoint on a stall, an error or a cancel, and
/// log (and drop) a completion that names another address or endpoint — one poll is outstanding
/// per controller, so its completion should be this device's; a mismatch means a wait invariant
/// broke somewhere. The arrived report and its length, or None.
fn consume<HC: HostController + ?Sized>(
    controller: &mut HC,
    device: &HidDevice,
    report: [u8; REPORT_BYTES],
    completion: Completion,
) -> Option<([u8; REPORT_BYTES], usize)> {
    if completion.address != device.address || completion.endpoint != device.endpoint {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: address {} endpoint {:#04x}: completion for address {} endpoint {:#04x} ({:?}) does not match the outstanding poll, dropped",
            device.address,
            device.endpoint,
            completion.address,
            completion.endpoint,
            completion.status
        );
        return None;
    }
    match completion.status {
        CompletionStatus::Completed if completion.transferred > 0 => {
            let len = (completion.transferred as usize).min(REPORT_BYTES);
            Some((report, len))
        }
        CompletionStatus::Stalled
        | CompletionStatus::Error
        | CompletionStatus::Cancelled
        | CompletionStatus::TimedOut => {
            crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: address {} endpoint {:#04x}: poll {:?}, clearing the halt",
                device.address,
                device.endpoint,
                completion.status
            );
            recover(controller, device);
            None
        }
        CompletionStatus::Completed => None,
    }
}

/// Stall/error/cancel recovery for one device's interrupt-IN endpoint: CLEAR_FEATURE
/// (ENDPOINT_HALT) to the device (USB 2.0 §9.4.5 returns its data toggle to DATA0), then the
/// host side's [`HostController::reset_toggle`] to match — and only then is the endpoint armed
/// again, by the caller.
fn recover<HC: HostController + ?Sized>(controller: &mut HC, device: &HidDevice) {
    // The pump between the clear-halt's completion polls is a no-op on every caller: on target
    // the controller runs by itself, and the host tests' fake completes on the poll.
    let mut pump = |_: &mut HC| {};
    if clear_halt(controller, device.address, device.endpoint, &mut pump) {
        controller.reset_toggle(device.address, device.endpoint);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::vec::Vec;

    use super::super::report::{KbdDecoder, MouseDecoder};
    use super::super::HidKind;
    use super::*;
    use crate::hw::usb::{Completion, InterruptEvent, PortStatus, Step, UrbError};

    /// A claimed device for the table: on `controller_index`, at `address`, interrupt-IN
    /// `endpoint`.
    fn device(controller_index: usize, address: u8, endpoint: u8, kind: HidKind) -> HidDevice {
        HidDevice {
            controller_index,
            address,
            endpoint,
            max_packet: 8,
            kind,
            report: [0; REPORT_BYTES],
            keyboard: KbdDecoder::new(),
            mouse: MouseDecoder::new(),
        }
    }

    /// What the seam did on the fake controller, in order.
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Event {
        /// A submit: the address, the endpoint, and the 8-byte SETUP packet when it is a
        /// control transfer.
        Submit(u8, u8, Option<[u8; 8]>),
        /// A completion poll.
        Poll,
        /// A cancel.
        Cancel,
        /// A data-toggle reset.
        ResetToggle(u8, u8),
    }

    /// A fake controller: one transfer outstanding at a time, scripted completions, and an event
    /// log of everything the seam does on it. A completion queued in `completions` is reported
    /// by the next poll only when it matches the outstanding transfer; `window` models the
    /// controller retiring the outstanding transfer on its own between the poll and the cancel
    /// (the cancel then returns None, and the completion is reported by the re-poll).
    struct Fake {
        completions: VecDeque<Completion>,
        /// The bytes copied into the poll's IN destination when the next completion is reported.
        next_data: Option<Vec<u8>>,
        /// A completion retired on its own in the cancel window, reported by the next poll.
        just_completed: Option<(Completion, Option<Vec<u8>>)>,
        /// Set by a test to simulate the autonomous retirement above.
        window: Option<(Completion, Option<Vec<u8>>)>,
        events: Vec<Event>,
        outstanding: Option<(u8, u8)>,
    }

    impl Fake {
        fn new() -> Self {
            Fake {
                completions: VecDeque::new(),
                next_data: None,
                just_completed: None,
                window: None,
                events: Vec::new(),
                outstanding: None,
            }
        }

        /// Another slice's submit took the controller: nothing outstanding anymore.
        fn orphan(&mut self) {
            self.outstanding = None;
        }
    }

    impl HostController for Fake {
        fn bring_up(&mut self, _report: &mut dyn FnMut(Step)) -> bool {
            true
        }

        fn reset(&mut self) -> bool {
            true
        }

        fn port_count(&self) -> u8 {
            2
        }

        fn port_status(&mut self, _port: u8) -> PortStatus {
            PortStatus::from_flags(0)
        }

        fn port_power(&mut self, _port: u8, _on: bool) {}

        fn port_reset(&mut self, _port: u8) -> bool {
            true
        }

        fn port_enable(&mut self, _port: u8, _on: bool) {}

        fn submit(&mut self, urb: &Urb<'_>) -> Result<(), UrbError> {
            let setup = match urb.transfer {
                Transfer::Out(data) if data.len() >= 8 => Some(data[..8].try_into().unwrap()),
                _ => None,
            };
            self.events
                .push(Event::Submit(urb.address, urb.endpoint, setup));
            if self.outstanding.is_some() {
                return Err(UrbError::Busy);
            }
            self.outstanding = Some((urb.address, urb.endpoint));
            Ok(())
        }

        fn poll_completion(&mut self, in_dest: &mut [u8]) -> Option<Completion> {
            self.events.push(Event::Poll);
            // A transfer retired on its own in the cancel window is reported first.
            if let Some((completion, data)) = self.just_completed.take() {
                if let Some(data) = data {
                    in_dest[..data.len()].copy_from_slice(&data);
                }
                return Some(completion);
            }
            // Otherwise only the outstanding transfer's completion is reported; anything else
            // queued is for a later transfer.
            let (address, endpoint) = self.outstanding?;
            if !self
                .completions
                .front()
                .is_some_and(|c| c.address == address && c.endpoint == endpoint)
            {
                return None;
            }
            let completion = self.completions.pop_front().unwrap();
            self.outstanding = None;
            if let Some(data) = self.next_data.take() {
                in_dest[..data.len()].copy_from_slice(&data);
            }
            Some(completion)
        }

        fn cancel(&mut self) -> Option<Completion> {
            self.events.push(Event::Cancel);
            if let Some((completion, data)) = self.window.take() {
                // The controller retired the outstanding transfer on its own in the window
                // between the poll and this cancel: nothing outstanding, but a completion
                // comes on the next poll.
                self.outstanding = None;
                self.just_completed = Some((completion, data));
                return None;
            }
            self.outstanding
                .take()
                .map(|(address, endpoint)| Completion {
                    address,
                    endpoint,
                    status: CompletionStatus::Cancelled,
                    transferred: 0,
                })
        }

        fn delay_us(&mut self, _microseconds: u32) {}

        fn reset_toggle(&mut self, address: u8, endpoint: u8) {
            self.events.push(Event::ResetToggle(address, endpoint));
        }

        fn reset_device_toggles(&mut self, _address: u8) {}

        fn handle_interrupt(&mut self) -> InterruptEvent {
            InterruptEvent {
                status: 0,
                changed_ports: 0,
            }
        }
    }

    /// CLEAR_FEATURE(ENDPOINT_HALT) to endpoint 0x81's setup packet.
    const CLEAR_HALT_81: [u8; 8] = [0x02, 0x01, 0x00, 0x00, 0x81, 0x00, 0x00, 0x00];

    /// Two devices on one controller: the poller keeps ONE outstanding poll per controller and
    /// round-robins — a pass that harvests the first device's report arms the second's next
    /// without cancelling anything, and a NAKed pass retires its poll (cancel) and arms the
    /// next device WITHOUT any halt recovery (nothing moved, nothing halted).
    #[test]
    fn one_outstanding_poll_per_controller_round_robin_across_devices() {
        let mut table = DeviceTable::new();
        let kbd = table.claim(device(0, 2, 0x81, HidKind::Keyboard)).unwrap();
        let mouse = table.claim(device(0, 3, 0x81, HidKind::Mouse)).unwrap();
        let mut fake = Fake::new();
        let mut state = ControllerState::new();

        // Pass 1: nothing outstanding — arms the keyboard, one submit, nothing else.
        assert_eq!(step(&mut fake, &mut table, 0, &mut state), None);
        assert_eq!(state.outstanding, Some(kbd));
        assert_eq!(
            fake.events,
            [Event::Submit(2, 0x81, None)],
            "one poll armed, no cancel"
        );

        // Pass 2: the keyboard's report ('a' down) arrived — harvested, and the mouse armed
        // next. No cancel: the harvest freed the controller before the arm.
        fake.completions.push_back(Completion {
            address: 2,
            endpoint: 0x81,
            status: CompletionStatus::Completed,
            transferred: 8,
        });
        fake.next_data = Some(std::vec![0x00, 0x00, 0x04, 0, 0, 0, 0, 0]);
        let (slot, report, len) =
            step(&mut fake, &mut table, 0, &mut state).expect("the keyboard's report arrived");
        assert_eq!(slot, kbd);
        assert_eq!(&report[..len], &[0x00, 0x00, 0x04, 0, 0, 0, 0, 0]);
        assert_eq!(
            state.outstanding,
            Some(mouse),
            "the next device armed after the harvest"
        );
        assert_eq!(
            fake.events[1..],
            [Event::Poll, Event::Submit(3, 0x81, None)],
            "harvest then arm, no cancel in between"
        );

        // Pass 3: the mouse's poll NAKed — cancel returns Some (our own poll was still
        // outstanding, merely NAKed), so NO recovery: the keyboard is armed again
        // (round-robin) with no CLEAR_FEATURE control transfer in between.
        assert_eq!(step(&mut fake, &mut table, 0, &mut state), None);
        assert_eq!(
            state.outstanding,
            Some(kbd),
            "round-robin back to the keyboard"
        );
        assert_eq!(
            fake.events[3..],
            [Event::Poll, Event::Cancel, Event::Submit(2, 0x81, None)],
            "NAKed poll retired, re-armed directly — no clear halt, no toggle reset"
        );
    }

    /// The cancel's Option tells the two idle outcomes apart: Some (our own NAKed poll was
    /// still outstanding) re-arms with no CLEAR_FEATURE control transfer, while None (another
    /// slice's submit took the controller between passes) recovers the endpoint — clear halt,
    /// then toggle reset — before re-arming.
    #[test]
    fn an_idle_naked_poll_rearms_without_recovery_but_an_orphan_cancel_recovers() {
        let mut table = DeviceTable::new();
        let kbd = table.claim(device(0, 2, 0x81, HidKind::Keyboard)).unwrap();
        let mut fake = Fake::new();
        let mut state = ControllerState::new();

        // Pass 1 arms the keyboard; pass 2 finds it NAKed: cancel Some → plain re-arm.
        step(&mut fake, &mut table, 0, &mut state);
        assert_eq!(step(&mut fake, &mut table, 0, &mut state), None);
        assert_eq!(
            fake.events,
            [
                Event::Submit(2, 0x81, None),
                Event::Poll,
                Event::Cancel,
                Event::Submit(2, 0x81, None),
            ],
            "the idle NAKed poll re-arms with no control transfer at all"
        );
        assert!(
            !fake
                .events
                .iter()
                .any(|e| matches!(e, Event::Submit(_, 0x00, Some(_)))),
            "no CLEAR_FEATURE went out for a merely NAKed poll"
        );
        assert_eq!(state.outstanding, Some(kbd));

        // Pass 3: another slice's submit cancelled our poll between passes (nothing
        // outstanding now, so cancel returns None and the re-poll finds nothing either) →
        // the endpoint is recovered before re-arm.
        fake.orphan(); // the orphan cancel, done by the other slice
        fake.completions.push_back(Completion {
            address: 2,
            endpoint: 0x00,
            status: CompletionStatus::Completed,
            transferred: 0,
        });
        assert_eq!(step(&mut fake, &mut table, 0, &mut state), None);
        assert_eq!(
            fake.events[4..],
            [
                Event::Poll,
                Event::Cancel,
                Event::Poll,
                Event::Submit(2, 0x00, Some(CLEAR_HALT_81)),
                Event::Poll,
                Event::ResetToggle(2, 0x81),
                Event::Submit(2, 0x81, None),
            ],
            "orphan-cancelled poll: re-poll finds nothing, then clear halt, reset toggle, re-arm"
        );
        assert_eq!(state.outstanding, Some(kbd));
    }

    /// The window between the poll and the cancel: the controller may retire the outstanding
    /// transfer on its own there (cancel returns None), and the completion it then reports is
    /// harvested by the re-poll — the report is not dropped and no recovery runs.
    #[test]
    fn a_completion_arriving_in_the_cancel_window_is_harvested_not_recovered() {
        let mut table = DeviceTable::new();
        let kbd = table.claim(device(0, 2, 0x81, HidKind::Keyboard)).unwrap();
        let mut fake = Fake::new();
        let mut state = ControllerState::new();
        step(&mut fake, &mut table, 0, &mut state); // arm the keyboard
        assert_eq!(state.outstanding, Some(kbd));
        // The keyboard's report completed on its own in the window: the cancel finds nothing
        // outstanding (None), and the re-poll brings the completion.
        fake.window = Some((
            Completion {
                address: 2,
                endpoint: 0x81,
                status: CompletionStatus::Completed,
                transferred: 8,
            },
            Some(std::vec![0x00, 0x00, 0x04, 0, 0, 0, 0, 0]),
        ));
        let (slot, report, len) = step(&mut fake, &mut table, 0, &mut state)
            .expect("the report is harvested from the cancel window");
        assert_eq!(slot, kbd);
        assert_eq!(&report[..len], &[0x00, 0x00, 0x04, 0, 0, 0, 0, 0]);
        assert_eq!(
            fake.events,
            [
                Event::Submit(2, 0x81, None),
                Event::Poll,
                Event::Cancel,
                Event::Poll,
                Event::Submit(2, 0x81, None),
            ],
            "harvested in the window and re-armed, with no CLEAR_FEATURE control transfer"
        );
        assert_eq!(state.outstanding, Some(kbd));
    }

    /// A completion for another device (a stale one) is not harvested as a report: the pass
    /// retires it and arms the next device, but nothing arrives.
    #[test]
    fn a_completion_for_another_address_is_not_a_report() {
        let mut table = DeviceTable::new();
        let kbd = table.claim(device(0, 2, 0x81, HidKind::Keyboard)).unwrap();
        let mut fake = Fake::new();
        let mut state = ControllerState::new();
        step(&mut fake, &mut table, 0, &mut state);
        assert_eq!(state.outstanding, Some(kbd));
        // A completion for address 9 arrives while our poll (address 2) is outstanding: the
        // controller reports it, the step consumes and drops it (logged), nothing arrives.
        fake.outstanding = Some((9, 0x81));
        fake.completions.push_back(Completion {
            address: 9,
            endpoint: 0x81,
            status: CompletionStatus::Completed,
            transferred: 8,
        });
        fake.next_data = Some(std::vec![0xFF; 8]);
        assert_eq!(
            step(&mut fake, &mut table, 0, &mut state),
            None,
            "another address's completion is not this device's report"
        );
        assert_eq!(state.outstanding, Some(kbd), "re-armed");
    }

    /// A stalled (then an errored) poll: the endpoint is never left halted — CLEAR_FEATURE
    /// (ENDPOINT_HALT) goes to the device, the host toggle is reset after it, and only then is
    /// the poll re-armed. No report comes back.
    #[test]
    fn a_stalled_or_errored_poll_clears_the_halt_resets_the_toggle_then_rearms() {
        for status in [CompletionStatus::Stalled, CompletionStatus::Error] {
            let mut table = DeviceTable::new();
            let kbd = table.claim(device(0, 2, 0x81, HidKind::Keyboard)).unwrap();
            let mut fake = Fake::new();
            let mut state = ControllerState::new();
            step(&mut fake, &mut table, 0, &mut state);
            assert_eq!(state.outstanding, Some(kbd));
            fake.events.clear();
            // The interrupt poll stalls/errors; the recovery's control transfer completes.
            fake.completions.push_back(Completion {
                address: 2,
                endpoint: 0x81,
                status,
                transferred: 0,
            });
            fake.completions.push_back(Completion {
                address: 2,
                endpoint: 0x00,
                status: CompletionStatus::Completed,
                transferred: 0,
            });
            assert_eq!(
                step(&mut fake, &mut table, 0, &mut state),
                None,
                "no report from a {status:?} poll"
            );
            assert_eq!(
                fake.events,
                [
                    Event::Poll,
                    Event::Submit(2, 0x00, Some(CLEAR_HALT_81)),
                    Event::Poll,
                    Event::ResetToggle(2, 0x81),
                    Event::Submit(2, 0x81, None),
                ],
                "clear halt, then reset toggle, then re-arm — in that order ({status:?})"
            );
            assert_eq!(state.outstanding, Some(kbd), "re-armed after the recovery");
        }
    }

    /// The poller starts exactly once, and the device table is write-once at boot: slots fill in
    /// claim order, a full table refuses one more, and `claimed` tracks the table.
    #[test]
    fn the_poller_starts_exactly_once_and_the_table_is_write_once_at_boot() {
        assert!(mark_poller_started(), "the first start goes through");
        assert!(!mark_poller_started());
        assert!(!mark_poller_started());

        let mut table = DeviceTable::new();
        assert!(!table.claimed());
        assert_eq!(table.claim(device(0, 2, 0x81, HidKind::Keyboard)), Some(0));
        assert_eq!(table.claim(device(1, 3, 0x82, HidKind::Mouse)), Some(1));
        assert!(table.claimed());
        assert_eq!(table.claim(device(0, 4, 0x81, HidKind::Keyboard)), Some(2));
        assert_eq!(table.claim(device(1, 5, 0x82, HidKind::Mouse)), Some(3));
        assert_eq!(
            table.claim(device(0, 6, 0x81, HidKind::Keyboard)),
            None,
            "a full table refuses one more"
        );
        assert_eq!(
            table.iter().map(|d| d.address).collect::<Vec<_>>(),
            [2, 3, 4, 5],
            "claim order"
        );
    }
}
