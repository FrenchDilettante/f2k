//! The simulated controller's schedule walker: [`Sim::run_frame`] walks the current frame's
//! frame-list entry, follows the TD chain in the attached TD array, retires each active TD
//! (clearing its active bit, writing the actual length into its control/status word's bits 10:0
//! as UHCI 1.1 section 3.2.2 specifies, leaving the token untouched, latching USBSTS when the TD
//! carries IOC or faulted), and advances FRNUM. A scripted [`Fault`] makes the next retired TD
//! fail, so the tests can pin the error mapping. A TD whose packet cannot reach the device —
//! the simulated device sits behind a root port that is not reset, enabled and running (see
//! [`super::port`]) — times out instead.
//!
//! The simulated device checks the data toggle of control transfers on endpoint 0 the way USB
//! 2.0 section 8.5.3 sets it: SETUP is DATA0, the data stage alternates from DATA1 (one packet
//! per TD), and the zero-length status stage is DATA1. A TD carrying the wrong toggle does not
//! retire: it stays active and the frame's walk stops there, as a real controller retries a
//! packet the device keeps answering out of sequence, so the transfer never completes and
//! [`Sim::toggle_mismatches`] counts the refusals. The stages are tracked per device address
//! from the SETUP the simulated device saw; a lone endpoint-0 TD with no SETUP before it is not
//! checked. Bulk toggles are not checked here.

use std::vec::Vec;

use super::super::td::{self, Td};
use super::super::*;
use super::Sim;

/// How the simulated device answers the next TD it retires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The device stalls the endpoint (control bit 22).
    Stall,
    /// Babble (bit 20).
    Babble,
    /// CRC/timeout after the retries (bit 18).
    CrcTimeout,
}

/// The stage of a control transfer an endpoint-0 TD runs, for the toggle check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ControlStage {
    Setup,
    Data,
    Status,
}

/// The simulated bus memory the schedule runs in: raw views of the test's frame-list and TD
/// arrays, at their bus addresses, so the simulated controller walks them like the real one.
pub(super) struct Schedule {
    frame_list: *mut u32,
    frame_list_entries: usize,
    tds: *mut Td,
    tds_bus: u32,
    td_count: usize,
    /// The packet staging buffer's raw view and bus base, when attached: the simulated device
    /// writes its IN responses here, at the TD's buffer pointer.
    data: *mut u8,
    data_bus: u32,
    data_len: usize,
}

// The schedule's raw views are test-only: the test owns the arrays for the Sim's whole
// lifetime, hands them over with `attach_schedule`, and touches them directly only after both
// the Sim and the controller borrowing it are dropped.
impl Sim {
    /// Attach the schedule the simulated controller runs: the frame list, and the TD array at
    /// bus address `tds_bus` (the frame list entries and the TD links are bus addresses, so
    /// the TD array's base is all the walker needs).
    pub fn attach_schedule(&mut self, frame_list: &mut [u32], tds: &mut [Td], tds_bus: u32) {
        self.sched = Some(Schedule {
            frame_list: frame_list.as_mut_ptr(),
            frame_list_entries: frame_list.len(),
            tds: tds.as_mut_ptr(),
            tds_bus,
            td_count: tds.len(),
            data: core::ptr::null_mut(),
            data_bus: 0,
            data_len: 0,
        });
    }

    /// Attach the packet staging buffer at bus address `data_bus`, so the simulated device can
    /// write its IN responses into the TDs' buffer pointers and the tests can read the staged
    /// SETUP packet back.
    pub fn attach_data(&mut self, data: &mut [u8], data_bus: u32) {
        let sched = self.sched.as_mut().expect("attach the schedule first");
        sched.data = data.as_mut_ptr();
        sched.data_bus = data_bus;
        sched.data_len = data.len();
    }

    /// Queue the bytes the simulated device sends back on the next IN DATA TD (in order).
    pub fn queue_response(&mut self, bytes: &[u8]) {
        self.responses.push_back(bytes.to_vec());
    }

    /// Read `len` bytes the driver staged at `offset` in the packet staging buffer (the SETUP
    /// packet sits at offset 0).
    pub fn staged(&self, offset: usize, len: usize) -> Vec<u8> {
        let sched = self.sched.as_ref().expect("no schedule attached");
        assert!(!sched.data.is_null(), "no data buffer attached");
        assert!(offset + len <= sched.data_len);
        // SAFETY: the test owns the array for the Sim's lifetime (see above).
        (0..len)
            .map(|i| unsafe { *sched.data.add(offset + i) })
            .collect()
    }

    /// Script how the simulated device answers the next TD it retires (None = success).
    pub fn set_fault(&mut self, fault: Option<Fault>) {
        self.fault = fault;
    }

    /// Script a short packet: the next DATA TD moves only `len` bytes.
    pub fn set_short_packet(&mut self, len: Option<u32>) {
        self.short_packet = len;
    }

    /// Read back TD `index` as the tests see it after the simulated controller ran.
    pub fn td(&self, index: usize) -> Td {
        let sched = self.sched.as_ref().expect("no schedule attached");
        assert!(index < sched.td_count);
        // SAFETY: the test owns the array for the Sim's lifetime (see above).
        unsafe { *sched.tds.add(index) }
    }

    /// Read back the frame list's entry at `frame`, as the tests see it after submission.
    pub fn frame_entry(&self, frame: usize) -> u32 {
        let sched = self.sched.as_ref().expect("no schedule attached");
        // SAFETY: the test owns the array for the Sim's lifetime (see above).
        unsafe { *sched.frame_list.add(frame % sched.frame_list_entries) }
    }

    /// Run one frame: walk the current frame's entry, retire the active TD chain hanging off
    /// it, latch USBSTS, and advance FRNUM. A faulted TD retires with its error bit and stops
    /// the chain, as the real controller does.
    pub fn run_frame(&mut self) {
        if !self.schedule_runs() {
            return;
        }
        let frame = usize::from(self.regs[FRNUM as usize / 2] & FRAME_NUMBER_MASK);
        self.regs[FRNUM as usize / 2] = (frame as u16 + 1) & FRAME_NUMBER_MASK;
        // Copy the schedule's views out (raw pointers are Copy), so `retire` can borrow self.
        let Some((frame_list, entries, tds, tds_bus, td_count)) =
            self.sched.as_ref().map(|sched| {
                (
                    sched.frame_list,
                    sched.frame_list_entries,
                    sched.tds,
                    sched.tds_bus,
                    sched.td_count,
                )
            })
        else {
            return;
        };
        // SAFETY: the test owns the arrays for the Sim's lifetime (see above).
        let entry = unsafe { *frame_list.add(frame % entries) };
        if entry & td::LINK_TERMINATE != 0 {
            // The frame's entry points at nothing (terminate).
            return;
        }
        let mut link = entry & !0xF;
        loop {
            if link & td::LINK_TERMINATE != 0 {
                break;
            }
            let Ok(index) = usize::try_from((link - tds_bus) / td::TD_BYTES as u32) else {
                break;
            };
            if index >= td_count {
                break;
            }
            // SAFETY: the index is in range (checked above) and the test owns the array.
            let td = unsafe { &mut *tds.add(index) };
            if !td::is_retired(td.control) {
                if !self.control_toggle_matches(td.token) {
                    // The device answers out of sequence: the TD stays active and the
                    // controller retries it on a later frame, never retiring it as a success.
                    self.toggle_mismatches += 1;
                    break;
                }
                // Nothing answers a packet the device's root port does not pass: it times out.
                let retired = if self.ports.device_reachable() {
                    self.retire(td)
                } else {
                    self.time_out(td)
                };
                self.advance_control_toggle(td.token, retired);
                if !retired {
                    // A faulted TD retires with its error bit and stops the chain.
                    break;
                }
            }
            link = td.link;
        }
    }

    /// The control stage a TD's token belongs to and the toggle the stage requires, for an
    /// endpoint-0 TD inside a control transfer the simulated device saw start: SETUP is DATA0,
    /// the zero-length status stage DATA1, a data-stage TD the toggle tracked since the SETUP.
    /// None for a TD that is not checked (another endpoint, or no SETUP seen on the address).
    fn control_stage(&self, token: u32) -> Option<(ControlStage, bool)> {
        if (token >> td::TOKEN_EP_SHIFT) & 0xF != 0 {
            return None;
        }
        if token & 0xFF == td::PID_SETUP {
            return Some((ControlStage::Setup, false));
        }
        let next = self.control_toggle[((token >> td::TOKEN_ADDR_SHIFT) & 0x7F) as usize]?;
        if td::maxlen_field(token) == td::MAXLEN_ZERO {
            Some((ControlStage::Status, true))
        } else {
            Some((ControlStage::Data, next))
        }
    }

    /// Whether the TD carries the toggle its control stage requires (true when unchecked).
    fn control_toggle_matches(&self, token: u32) -> bool {
        self.control_stage(token)
            .is_none_or(|(_, data1)| (token & td::TOKEN_TOGGLE != 0) == data1)
    }

    /// Move the address's control-transfer toggle on past a TD that just ran: a retired SETUP
    /// starts the data stage at DATA1, each retired data-stage TD (one packet) flips it, and the
    /// status stage or any fault ends the transfer.
    fn advance_control_toggle(&mut self, token: u32, retired: bool) {
        let Some((stage, data1)) = self.control_stage(token) else {
            return;
        };
        let slot = &mut self.control_toggle[((token >> td::TOKEN_ADDR_SHIFT) & 0x7F) as usize];
        *slot = match (retired, stage) {
            (false, _) | (true, ControlStage::Status) => None,
            (true, ControlStage::Setup) => Some(true),
            (true, ControlStage::Data) => Some(!data1),
        };
    }

    /// Retire one active TD: clear the active bit, write the actual length into the
    /// control/status word (bytes - 1, 0x7FF for none; the token is only read), and latch USBSTS
    /// (the error interrupt on a fault, the IOC interrupt on a clean retire of an IOC TD). A SETUP
    /// TD's staged packet decides whether the simulated hub answers the request (hub-class
    /// recipient) or the queued device responses do. An IN data-stage TD also gets the response
    /// written into its buffer, as the real device's data lands in the TD's buffer pointer. False
    /// when the TD faulted and the chain stops there.
    fn retire(&mut self, td: &mut Td) -> bool {
        if td.token & 0xFF == td::PID_SETUP {
            // Read the staged SETUP packet (the buffer's start) and let the simulated hub
            // answer it when it is a hub-class request.
            let setup = self.sched.as_ref().and_then(|sched| {
                if sched.data.is_null() {
                    return None;
                }
                let offset = td.buffer.wrapping_sub(sched.data_bus) as usize;
                if offset + 8 > sched.data_len {
                    return None;
                }
                let mut packet = [0u8; 8];
                // SAFETY: the test owns the array for the Sim's lifetime (see above).
                for (i, byte) in packet.iter_mut().enumerate() {
                    *byte = unsafe { *sched.data.add(offset + i) };
                }
                Some(packet)
            });
            if let Some(packet) = setup {
                self.hub_class_request(&packet);
            }
        }
        let maxlen = td::maxlen_field(td.token);
        let mut actual = 0;
        if maxlen != td::MAXLEN_ZERO {
            // The actual length: the response the request drew (the simulated hub's, else the
            // queued device response), else the scripted short packet, else the full max
            // length.
            actual = self.short_packet.take().unwrap_or(maxlen + 1);
            if td.token & 0xFF == td::PID_IN {
                let response = self
                    .hub
                    .as_mut()
                    .and_then(|hub| hub.pending.take())
                    .or_else(|| self.responses.pop_front());
                if let Some(response) = response {
                    let len = response.len().min((maxlen + 1) as usize);
                    if let Some(sched) = self.sched.as_ref() {
                        let offset = td.buffer.wrapping_sub(sched.data_bus) as usize;
                        if offset + len <= sched.data_len {
                            // SAFETY: the test owns the array for the Sim's lifetime (see above).
                            unsafe {
                                core::ptr::copy_nonoverlapping(
                                    response.as_ptr(),
                                    sched.data.add(offset),
                                    len,
                                )
                            };
                        }
                    }
                    actual = len as u32;
                }
            }
        }
        let mut control =
            (td.control & !(td::CTL_ACTIVE | td::CTL_ACTLEN_MASK)) | td::actlen_field(actual);
        match self.fault.take() {
            Some(Fault::Stall) => control |= td::CTL_STALLED,
            Some(Fault::Babble) => control |= td::CTL_BABBLE,
            Some(Fault::CrcTimeout) => control |= td::CTL_CRC_TIMEOUT,
            None => {}
        }
        let faulted = control & td::CTL_ERROR_MASK != 0;
        if faulted {
            self.regs[USBSTS as usize / 2] |= STS_USBERR;
        } else if control & td::CTL_IOC != 0 {
            self.regs[USBSTS as usize / 2] |= STS_USBINT;
        }
        td.control = control;
        !faulted
    }

    /// Retire one TD no device answered (its port does not pass the packet): the controller's
    /// retries time out, so the TD retires with CRC/timeout, nothing moved, and the error
    /// interrupt latched. False: the chain stops here.
    fn time_out(&mut self, td: &mut Td) -> bool {
        td.control = (td.control & !(td::CTL_ACTIVE | td::CTL_ACTLEN_MASK))
            | td::actlen_field(0)
            | td::CTL_CRC_TIMEOUT;
        self.regs[USBSTS as usize / 2] |= STS_USBERR;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// run_frame walks the current frame's entry, retires the chain's active TDs, latches
    /// USBSTS.USBINT for the IOC TD, and advances FRNUM; a terminate entry runs nothing.
    #[test]
    fn run_frame_retires_the_frame_s_td_chain_and_advances_the_frame_number() {
        let mut sim = Sim::new(0xC000);
        let mut frame_list = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let tds_token = td::token(td::PID_IN, 1, 0, true, td::MAXLEN_ZERO);
        let mut tds = [
            Td {
                link: td::link(0x1010, true),
                token: tds_token,
                control: td::CTL_ACTIVE | td::CTL_RETRIES | td::CTL_IOC,
                buffer: 0x2000,
            },
            Td::default(),
            Td::default(),
        ];
        sim.attach_schedule(&mut frame_list, &mut tds, 0x1000);
        sim.regs[FRNUM as usize / 2] = 5;

        // A terminate entry runs nothing but still advances the frame.
        sim.run_frame();
        assert_eq!(sim.regs[FRNUM as usize / 2], 6);
        assert_eq!(sim.td(0).control & td::CTL_ACTIVE, td::CTL_ACTIVE);
        assert_eq!(sim.regs[USBSTS as usize / 2], 0);

        // Point frame 6's entry at the TD and run: it retires, USBINT latches, FRNUM advances.
        frame_list[6] = 0x1000 | td::ENTRY_TD;
        sim.run_frame();
        assert_eq!(sim.regs[FRNUM as usize / 2], 7);
        let retired = sim.td(0);
        assert_eq!(retired.control & td::CTL_ACTIVE, 0, "retired");
        assert_eq!(retired.control & td::CTL_IOC, td::CTL_IOC, "IOC stays set");
        assert_eq!(
            retired.control & td::CTL_ACTLEN_MASK,
            td::ACTLEN_ZERO,
            "a zero-length packet"
        );
        assert_eq!(retired.token, tds_token);
        assert_eq!(
            sim.regs[USBSTS as usize / 2],
            STS_USBINT,
            "IOC latched USBINT"
        );

        // A retired TD is skipped on the next frame (no double retire, no new interrupt).
        sim.regs[USBSTS as usize / 2] = 0;
        frame_list[7] = 0x1000 | td::ENTRY_TD;
        sim.run_frame();
        assert_eq!(sim.regs[USBSTS as usize / 2], 0);
    }

    /// A scripted fault retires the TD with its error bit, latches the error interrupt, and
    /// a short packet writes the actual length into the control/status word, the token
    /// untouched.
    #[test]
    fn run_frame_maps_the_scripted_faults_and_short_packets() {
        let mut sim = Sim::new(0xC000);
        let mut frame_list = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [
            Td {
                link: td::link(0x1010, true),
                token: td::token(td::PID_OUT, 1, 0, true, 7),
                control: td::CTL_ACTIVE | td::CTL_RETRIES,
                buffer: 0x2000,
            },
            Td::default(),
            Td::default(),
        ];
        sim.attach_schedule(&mut frame_list, &mut tds, 0x1000);
        sim.regs[FRNUM as usize / 2] = 0;
        frame_list[0] = 0x1000 | td::ENTRY_TD;

        // A stall: control bit 22, the error interrupt.
        sim.set_fault(Some(Fault::Stall));
        sim.run_frame();
        assert_eq!(sim.td(0).control & td::CTL_STALLED, td::CTL_STALLED);
        assert_eq!(sim.regs[USBSTS as usize / 2], STS_USBERR);

        // Babble and CRC/timeout map to their bits the same way.
        for (fault, bit) in [
            (Fault::Babble, td::CTL_BABBLE),
            (Fault::CrcTimeout, td::CTL_CRC_TIMEOUT),
        ] {
            let mut sim = Sim::new(0xC000);
            let mut frame_list = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
            let mut tds = [
                Td {
                    link: td::link(0x1010, true),
                    token: td::token(td::PID_OUT, 1, 0, true, 7),
                    control: td::CTL_ACTIVE | td::CTL_RETRIES | td::CTL_IOC,
                    buffer: 0x2000,
                },
                Td::default(),
                Td::default(),
            ];
            sim.attach_schedule(&mut frame_list, &mut tds, 0x1000);
            frame_list[0] = 0x1000 | td::ENTRY_TD;
            sim.set_fault(Some(fault));
            sim.run_frame();
            assert_eq!(sim.td(0).control & bit, bit, "{fault:?}");
            assert_eq!(sim.regs[USBSTS as usize / 2], STS_USBERR);
        }

        // A short packet: the control/status word's actual length field reads back actual - 1;
        // the token still carries the max length the driver asked for.
        let mut sim = Sim::new(0xC000);
        let mut frame_list = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [
            Td {
                link: td::link(0x1010, true),
                token: td::token(td::PID_IN, 1, 0, true, 63),
                control: td::CTL_ACTIVE | td::CTL_RETRIES,
                buffer: 0x2000,
            },
            Td::default(),
            Td::default(),
        ];
        sim.attach_schedule(&mut frame_list, &mut tds, 0x1000);
        frame_list[0] = 0x1000 | td::ENTRY_TD;
        sim.set_short_packet(Some(5));
        sim.run_frame();
        let retired = sim.td(0);
        assert_eq!(
            retired.control & td::CTL_ACTLEN_MASK,
            4,
            "bits 10:0 hold bytes - 1"
        );
        assert_eq!(td::actual_len(retired.control), 5);
        assert_eq!(
            retired.token,
            td::token(td::PID_IN, 1, 0, true, 63),
            "the controller never modifies the token"
        );
    }

    /// The simulated device checks control-transfer toggles (USB 2.0 section 8.5.3): the
    /// driver's chains (SETUP DATA0, data DATA1, status DATA1) retire, while a chain whose
    /// status stage carries DATA0 — the bug the status stage once had — leaves the status TD
    /// active frame after frame, so the transfer never completes; a DATA0 data stage likewise.
    #[test]
    fn control_transfers_with_the_wrong_toggle_never_complete() {
        use crate::hw::usb::uhci::transfer;
        use crate::hw::usb::{CompletionStatus, Transfer, Urb};
        const TDS_BUS: u32 = 0x0050_1000;
        const DATA_BUS: u32 = 0x0050_2000;

        // Run `urb`'s chain, with `patch` applied to the built TDs, over three frames; the
        // completion (if any) and the refusals counted.
        let run = |urb: &Urb<'_>, patch: &dyn Fn(&mut [Td])| {
            let mut sim = Sim::new(0xC000);
            let mut frame_list = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
            let mut tds = [Td::default(); TD_SLOTS];
            let mut data = [0u8; DATA_BYTES];
            let mut pending =
                transfer::build_control_chain(urb, &mut tds, TDS_BUS, &mut data, DATA_BUS)
                    .expect("the chain fits");
            patch(&mut tds);
            // The chain hangs off frames 0, 1 and 2, so the controller retries it each frame.
            for frame in 0..3 {
                pending.frame = frame;
                transfer::link(&mut frame_list, TDS_BUS, &mut pending);
            }
            sim.attach_schedule(&mut frame_list, &mut tds, TDS_BUS);
            sim.attach_data(&mut data, DATA_BUS);
            for _ in 0..3 {
                sim.run_frame();
            }
            let mismatches = sim.toggle_mismatches;
            drop(sim);
            (transfer::completion(&tds, &pending), mismatches)
        };

        // A no-data SET_ADDRESS: SETUP + status IN. As built, it completes.
        let set_address = [0x00, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00];
        let urb = Urb {
            address: 0,
            endpoint: 0,
            transfer: Transfer::Out(&set_address),
        };
        let (done, mismatches) = run(&urb, &|_| {});
        assert_eq!(done.map(|d| d.status), Some(CompletionStatus::Completed));
        assert_eq!(mismatches, 0);
        // The status stage forced back to DATA0: the status TD never retires.
        let (done, mismatches) = run(&urb, &|tds| tds[1].token &= !td::TOKEN_TOGGLE);
        assert_eq!(done, None, "a DATA0 status IN never completes");
        assert_eq!(mismatches, 3, "refused on every frame");

        // A GET_DESCRIPTOR with an IN data stage and a status OUT: as built, it completes.
        let mut buffer = [0u8; 8 + 18];
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00]);
        let urb = Urb {
            address: 1,
            endpoint: 0,
            transfer: Transfer::In(&mut buffer),
        };
        let (done, mismatches) = run(&urb, &|_| {});
        assert_eq!(done.map(|d| d.status), Some(CompletionStatus::Completed));
        assert_eq!(mismatches, 0);
        // A DATA0 status OUT, or a DATA0 data stage, never completes either.
        let (done, _) = run(&urb, &|tds| tds[2].token &= !td::TOKEN_TOGGLE);
        assert_eq!(done, None, "a DATA0 status OUT never completes");
        let (done, _) = run(&urb, &|tds| tds[1].token &= !td::TOKEN_TOGGLE);
        assert_eq!(done, None, "a DATA0 data stage never completes");
        // A DATA1 SETUP is refused too.
        let (done, _) = run(&urb, &|tds| tds[0].token |= td::TOKEN_TOGGLE);
        assert_eq!(done, None, "a DATA1 SETUP never completes");
    }

    /// End to end over the simulated controller: a device answering a control IN or a bulk
    /// IN with fewer bytes than asked reports the shorter length through the completion, and
    /// the copy-back hands the caller only the bytes received.
    #[test]
    fn short_in_transfers_report_the_bytes_received() {
        use crate::hw::usb::uhci::transfer;
        use crate::hw::usb::{CompletionStatus, Transfer, Urb};
        const TDS_BUS: u32 = 0x0050_1000;
        const DATA_BUS: u32 = 0x0050_2000;

        // A GET_DESCRIPTOR asking for 18 bytes that the device answers with 10.
        let mut sim = Sim::new(0xC000);
        let mut frame_list = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        let mut data = [0xEEu8; DATA_BYTES];
        let mut buffer = [0u8; 8 + 18];
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00]);
        let urb = Urb {
            address: 1,
            endpoint: 0,
            transfer: Transfer::In(&mut buffer),
        };
        let mut pending =
            transfer::build_control_chain(&urb, &mut tds, TDS_BUS, &mut data[..64], DATA_BUS)
                .expect("the chain fits");
        // The staging area past the SETUP packet holds stale bytes.
        data[8..64].fill(0xEE);
        transfer::link(&mut frame_list, TDS_BUS, &mut pending);
        sim.attach_schedule(&mut frame_list, &mut tds, TDS_BUS);
        sim.attach_data(&mut data, DATA_BUS);
        sim.queue_response(&[0x12; 10]);
        sim.run_frame();
        let data_td = sim.td(1);
        assert_eq!(
            td::maxlen_field(data_td.token),
            17,
            "the token keeps the max length"
        );
        drop(sim);
        let done = transfer::completion(&tds, &pending).expect("the chain retired");
        assert_eq!(done.status, CompletionStatus::Completed);
        assert_eq!(done.transferred, 10);
        let mut dest = [0u8; 18];
        transfer::copy_back_in(&data, &pending, &done, &mut dest);
        assert_eq!(&dest[..10], &[0x12; 10]);
        assert_eq!(&dest[10..], &[0u8; 8], "no stale staging bytes");

        // A bulk IN asking for 64 bytes that the device answers with a 13-byte CSW.
        let mut sim = Sim::new(0xC000);
        let mut frame_list = [ENTRY_TERMINATE; FRAME_LIST_ENTRIES];
        let mut tds = [Td::default(); TD_SLOTS];
        let mut data = [0u8; DATA_BYTES];
        let mut buffer = [0u8; 64];
        let urb = Urb {
            address: 1,
            endpoint: 0x82,
            transfer: Transfer::In(&mut buffer),
        };
        let mut pending =
            transfer::build_bulk_chain(&urb, &mut tds, TDS_BUS, &mut data, DATA_BUS, false)
                .expect("the chain fits");
        data[..64].fill(0xEE);
        transfer::link(&mut frame_list, TDS_BUS, &mut pending);
        sim.attach_schedule(&mut frame_list, &mut tds, TDS_BUS);
        sim.attach_data(&mut data, DATA_BUS);
        sim.queue_response(&[0x53; 13]);
        sim.run_frame();
        drop(sim);
        let done = transfer::completion(&tds, &pending).expect("the chain retired");
        assert_eq!(done.transferred, 13);
        assert_eq!(
            transfer::bulk_packets(done.transferred),
            1,
            "one packet moved"
        );
        let mut dest = [0u8; 64];
        transfer::copy_back_in(&data, &pending, &done, &mut dest);
        assert_eq!(&dest[..13], &[0x53; 13]);
        assert_eq!(&dest[13..], &[0u8; 51], "no stale staging bytes");
    }
}
