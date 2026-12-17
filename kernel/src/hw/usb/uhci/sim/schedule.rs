//! The simulated controller's schedule walker, modelled on UHCI 1.1 sections 3.2-3.4:
//! [`Sim::run_frame`] visits the current frame's frame-list entry (one entry per frame, in
//! order) and walks it as the controller does, then advances FRNUM.
//!
//! - A queue head (Q set) runs its queue: the TD at its element pointer is executed; when it
//!   completes successfully the element pointer advances to the TD's link and, if that link carries
//!   Vf (depth first), the next TD runs in the same frame, else the walk moves on to the queue
//!   head's horizontal link. A NAK leaves the TD active and the element pointer on it (the queue is
//!   retried next frame); an error or stall retires the TD with its error bits and the element
//!   pointer stays (the queue stops); a short packet on a TD carrying SPD retires it and stops the
//!   queue the same way. An element pointer on a retired TD runs nothing.
//! - A bare TD (Q clear) is executed horizontally: whatever its result, the walk follows its link
//!   pointer — so a chain hung straight off a frame entry runs its STATUS after a NAKed DATA, runs
//!   on past a stall, and reads the next transaction's data into the TDs after a short one.
//!
//! Executing an active TD retires it (clearing its active bit, writing the actual length into
//! its control/status word's bits 10:0 as section 3.2.2 specifies, leaving the token untouched,
//! latching USBSTS when the TD carries IOC or faulted). A scripted [`Fault`] makes the next
//! retired TD fail and [`Sim::set_naks`] makes the device NAK a number of packets first, so the
//! tests can pin the error mapping and the retry. A TD whose packet cannot reach the device — the
//! simulated device sits behind a root port that is not reset, enabled and running (see
//! [`super::port`]) — times out instead. The simulated device answers one IN TD with one queued
//! response, whatever the TD's max length: it tolerates the driver's multi-packet TDs.
//!
//! The simulated device checks the data toggle of control transfers on endpoint 0 the way USB
//! 2.0 section 8.5.3 sets it: SETUP is DATA0, the data stage alternates from DATA1 (one packet
//! per TD), and the zero-length status stage is DATA1. A TD carrying the wrong toggle does not
//! retire: it stays active as a real controller retries a packet the device keeps answering out
//! of sequence, so the transfer never completes and [`Sim::toggle_mismatches`] counts the
//! refusals. The stages are tracked per device address from the SETUP the simulated device saw; a
//! lone endpoint-0 TD with no SETUP before it is not checked. Bulk toggles are not checked here.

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

/// The most schedule elements one frame's walk visits, and one queue runs: a malformed schedule
/// that loops ends the frame there.
const MAX_ELEMENTS: usize = 256;

/// What executing one active TD came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Retired: the full max length moved (or any OUT/SETUP/zero-length handshake).
    Done,
    /// Retired: an IN TD that moved less than its max length.
    Short,
    /// Not answered this time (a NAK, or refused for its toggle): the TD stays active.
    Nak,
    /// Retired with an error bit (stall, babble, CRC/timeout).
    Failed,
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

    /// Script the device to NAK its next `count` packets (any but a SETUP, which a device must
    /// accept): each NAKed TD stays active, its NAK bit set, and is retried on a later frame.
    pub fn set_naks(&mut self, count: u32) {
        self.naks = count;
    }

    /// Resolve a link pointer's address to its 16-byte slot in the attached TD array (queue heads
    /// and TDs alike), if it falls inside it.
    fn slot(&self, link: u32) -> Option<*mut Td> {
        let sched = self.sched.as_ref()?;
        let offset = (link & !0xF).checked_sub(sched.tds_bus)? as usize;
        let index = offset / td::TD_BYTES;
        // SAFETY: the index is in range and the test owns the array (see above).
        (index < sched.td_count).then(|| unsafe { sched.tds.add(index) })
    }

    /// Run one frame: walk the current frame's entry — queue heads run their queues, bare TDs
    /// run horizontally — and advance FRNUM. A malformed schedule that loops ends the frame after
    /// [`MAX_ELEMENTS`] elements.
    pub fn run_frame(&mut self) {
        if !self.schedule_runs() {
            return;
        }
        let frame = usize::from(self.regs[FRNUM as usize / 2] & FRAME_NUMBER_MASK);
        self.regs[FRNUM as usize / 2] = (frame as u16 + 1) & FRAME_NUMBER_MASK;
        let Some((frame_list, entries)) = self
            .sched
            .as_ref()
            .map(|sched| (sched.frame_list, sched.frame_list_entries))
        else {
            return;
        };
        // SAFETY: the test owns the arrays for the Sim's lifetime (see above).
        let mut link = unsafe { *frame_list.add(frame % entries) };
        for _ in 0..MAX_ELEMENTS {
            if link & td::LINK_TERMINATE != 0 {
                break;
            }
            let Some(slot) = self.slot(link) else {
                break;
            };
            // SAFETY: the slot is in the test's array (see above).
            let element = unsafe { &mut *slot };
            if link & td::LINK_QUEUE_HEAD != 0 {
                self.run_queue(element);
            } else if !td::is_retired(element.control) {
                // A bare TD: executed, and its link followed whatever the result.
                self.execute(element);
            }
            link = element.link;
        }
    }

    /// Run the queue under queue head `qh` (its dword 1 the element pointer): execute the
    /// element TD, advancing the element pointer only past a TD that completed (a short packet
    /// with SPD does not), and go on down the queue while the TD's link carries Vf.
    fn run_queue(&mut self, qh: &mut Td) {
        for _ in 0..MAX_ELEMENTS {
            let element = qh.control;
            if element & (td::LINK_TERMINATE | td::LINK_QUEUE_HEAD) != 0 {
                return;
            }
            let Some(slot) = self.slot(element) else {
                return;
            };
            // SAFETY: the slot is in the test's array (see above).
            let td = unsafe { &mut *slot };
            if td::is_retired(td.control) {
                // The queue stopped on this TD (an error, or a short packet with SPD).
                return;
            }
            match self.execute(td) {
                Outcome::Nak | Outcome::Failed => return,
                Outcome::Short if td.control & td::CTL_SPD != 0 => return,
                Outcome::Done | Outcome::Short => {
                    qh.control = td.link;
                    if td.link & td::LINK_DEPTH_FIRST == 0 {
                        return;
                    }
                }
            }
        }
    }

    /// Execute one active TD as the simulated device answers it: refused for a wrong control
    /// toggle (it stays active), timed out behind a port that does not pass it, NAKed while the
    /// script says so, else retired.
    fn execute(&mut self, td: &mut Td) -> Outcome {
        if !self.control_toggle_matches(td.token) {
            // The device answers out of sequence: the TD stays active and the controller
            // retries it on a later frame, never retiring it as a success.
            self.toggle_mismatches += 1;
            return Outcome::Nak;
        }
        // Nothing answers a packet the device's root port does not pass: it times out.
        if !self.ports.device_reachable() {
            self.time_out(td);
            self.advance_control_toggle(td.token, false);
            return Outcome::Failed;
        }
        if self.naks > 0 && td.token & 0xFF != td::PID_SETUP {
            self.naks -= 1;
            td.control |= td::CTL_NAKED;
            return Outcome::Nak;
        }
        let outcome = self.retire(td);
        self.advance_control_toggle(td.token, outcome != Outcome::Failed);
        self.retired.push(td.token);
        outcome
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
    /// written into its buffer, as the real device's data lands in the TD's buffer pointer. The
    /// outcome: failed, short (an IN TD that moved less than its max length), or done.
    fn retire(&mut self, td: &mut Td) -> Outcome {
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
        if faulted {
            Outcome::Failed
        } else if td::is_short(control, td.token) {
            Outcome::Short
        } else {
            Outcome::Done
        }
    }

    /// Retire one TD no device answered (its port does not pass the packet): the controller's
    /// retries time out, so the TD retires with CRC/timeout, nothing moved, and the error
    /// interrupt latched.
    fn time_out(&mut self, td: &mut Td) {
        td.control = (td.control & !(td::CTL_ACTIVE | td::CTL_ACTLEN_MASK))
            | td::actlen_field(0)
            | td::CTL_CRC_TIMEOUT;
        self.regs[USBSTS as usize / 2] |= STS_USBERR;
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;

    use super::*;
    use crate::hw::usb::uhci::{qh, transfer};
    use crate::hw::usb::{CompletionStatus, Transfer, Urb};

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

    const TDS_BUS: u32 = 0x0050_1000;
    const DATA_BUS: u32 = 0x0050_2000;

    /// The schedule's arrays for one walker test: the frame list, the TD array (queue heads
    /// first) and the staging buffer.
    struct Rig {
        frame_list: [u32; FRAME_LIST_ENTRIES],
        tds: [Td; TD_SLOTS],
        data: [u8; DATA_BYTES],
    }

    impl Rig {
        /// The skeleton laid (every entry on the control queue head, then the bulk one).
        fn new() -> Box<Self> {
            let mut rig = Box::new(Rig {
                frame_list: [ENTRY_TERMINATE; FRAME_LIST_ENTRIES],
                tds: [Td::default(); TD_SLOTS],
                data: [0u8; DATA_BYTES],
            });
            qh::build_skeleton(&mut rig.frame_list, Some(&mut rig.tds), TDS_BUS);
            rig
        }

        /// A Sim walking this rig's arrays.
        fn sim(&mut self) -> Sim {
            let mut sim = Sim::new(0xC000);
            sim.attach_schedule(&mut self.frame_list, &mut self.tds, TDS_BUS);
            sim.attach_data(&mut self.data, DATA_BUS);
            sim
        }

        /// Build `urb`'s chain the driver's way in the chain area: the pending transfer.
        fn build(&mut self, urb: &Urb<'_>) -> transfer::Pending {
            let chain = &mut self.tds[qh::QH_SLOTS..];
            let bus = qh::chain_bus(TDS_BUS);
            if transfer::is_control(urb) {
                transfer::build_control_chain(urb, chain, bus, &mut self.data, DATA_BUS)
            } else {
                transfer::build_bulk_chain(urb, chain, bus, &mut self.data, DATA_BUS, false)
            }
            .expect("the chain fits")
        }

        /// Chain TD `index`, as the walker left it.
        fn td(&self, index: usize) -> Td {
            self.tds[qh::QH_SLOTS + index]
        }
    }

    /// A GET_DESCRIPTOR(device, `len`) control IN to address 1.
    fn get_descriptor(buffer: &mut [u8]) -> Urb<'_> {
        let len = (buffer.len() - 8) as u8;
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, len, 0x00]);
        Urb {
            address: 1,
            endpoint: 0,
            transfer: Transfer::In(buffer),
        }
    }

    /// The simulated device checks control-transfer toggles (USB 2.0 section 8.5.3): the
    /// driver's chains (SETUP DATA0, data DATA1, status DATA1) retire, while a chain whose
    /// status stage carries DATA0 — the bug the status stage once had — leaves the status TD
    /// active frame after frame, so the transfer never completes; a DATA0 data stage likewise.
    #[test]
    fn control_transfers_with_the_wrong_toggle_never_complete() {
        // Run `urb`'s chain off the control queue, with `patch` applied to the built TDs, over
        // three frames; the completion (if any) and the refusals counted.
        let run = |urb: &Urb<'_>, patch: &dyn Fn(&mut [Td])| {
            let mut rig = Rig::new();
            let pending = rig.build(urb);
            patch(&mut rig.tds[qh::QH_SLOTS..]);
            qh::link(&mut rig.tds, TDS_BUS, &pending);
            let mut sim = rig.sim();
            for _ in 0..3 {
                sim.run_frame();
            }
            let mismatches = sim.toggle_mismatches;
            drop(sim);
            let done = qh::poll(&mut rig.tds, TDS_BUS, &pending);
            (done.map(|done| done.completion.status), mismatches)
        };

        // A no-data SET_ADDRESS: SETUP + status IN. As built, it completes.
        let set_address = [0x00, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00];
        let urb = Urb {
            address: 0,
            endpoint: 0,
            transfer: Transfer::Out(&set_address),
        };
        assert_eq!(run(&urb, &|_| {}), (Some(CompletionStatus::Completed), 0));
        // The status stage forced back to DATA0: the status TD never retires.
        let (done, mismatches) = run(&urb, &|tds| tds[1].token &= !td::TOKEN_TOGGLE);
        assert_eq!(done, None, "a DATA0 status IN never completes");
        assert_eq!(mismatches, 3, "refused on every frame");

        // A GET_DESCRIPTOR with an IN data stage and a status OUT: as built, it completes.
        let mut buffer = [0u8; 8 + 18];
        let urb = get_descriptor(&mut buffer);
        assert_eq!(run(&urb, &|_| {}), (Some(CompletionStatus::Completed), 0));
        // A DATA0 status OUT, or a DATA0 data stage, never completes either.
        let (done, _) = run(&urb, &|tds| tds[2].token &= !td::TOKEN_TOGGLE);
        assert_eq!(done, None, "a DATA0 status OUT never completes");
        let (done, _) = run(&urb, &|tds| tds[1].token &= !td::TOKEN_TOGGLE);
        assert_eq!(done, None, "a DATA0 data stage never completes");
        // A DATA1 SETUP is refused too.
        let (done, _) = run(&urb, &|tds| tds[0].token |= td::TOKEN_TOGGLE);
        assert_eq!(done, None, "a DATA1 SETUP never completes");
    }

    /// Under a queue head the walker runs a depth-first chain within one frame, from whichever
    /// frame entry it is in; a NAK leaves the TD active and the element pointer on it, and the
    /// queue resumes on the next frame in order (SETUP, then DATA, then STATUS).
    #[test]
    fn a_queue_runs_depth_first_and_retries_a_naked_td_next_frame() {
        let mut rig = Rig::new();
        let mut buffer = [0u8; 8 + 18];
        let pending = rig.build(&get_descriptor(&mut buffer));
        qh::link(&mut rig.tds, TDS_BUS, &pending);
        let mut sim = rig.sim();
        sim.regs[FRNUM as usize / 2] = 777;
        sim.queue_response(&[0x12; 18]);
        sim.set_naks(2);
        sim.run_frame();
        let setup_only = sim.retired.clone();
        sim.run_frame();
        sim.run_frame();
        let retired = sim.retired.clone();
        drop(sim);
        assert_eq!(
            setup_only.len(),
            1,
            "SETUP ran, the NAKed DATA stopped the queue"
        );
        let pids: Vec<u32> = retired.iter().map(|token| token & 0xFF).collect();
        assert_eq!(pids, [td::PID_SETUP, td::PID_IN, td::PID_OUT], "in order");
        assert_ne!(rig.td(1).control & td::CTL_NAKED, 0, "the NAK bit stays");
        assert_eq!(qh::element(&rig.tds[qh::QH_CONTROL]), td::LINK_TERMINATE);
        let done = qh::poll(&mut rig.tds, TDS_BUS, &pending).expect("done");
        assert_eq!(done.completion.status, CompletionStatus::Completed);
        assert_eq!(done.completion.transferred, 18);
    }

    /// Without Vf the walker runs one TD of the queue per frame (breadth first) and moves on to
    /// the next queue head; with no queue head the chain hung straight off a frame entry runs
    /// horizontally: a NAKed DATA stage is followed by the STATUS stage in the same frame.
    #[test]
    fn breadth_first_queues_and_bare_tds_run_as_the_controller_runs_them() {
        let mut rig = Rig::new();
        let mut buffer = [0u8; 8 + 18];
        let pending = rig.build(&get_descriptor(&mut buffer));
        for td in &mut rig.tds[qh::QH_SLOTS..] {
            td.link &= !td::LINK_DEPTH_FIRST;
        }
        qh::link(&mut rig.tds, TDS_BUS, &pending);
        let mut sim = rig.sim();
        sim.queue_response(&[0x12; 18]);
        let mut per_frame = Vec::new();
        for _ in 0..3 {
            sim.run_frame();
            per_frame.push(sim.retired.len());
        }
        assert_eq!(per_frame, [1, 2, 3], "one TD a frame");
        drop(sim);

        // The old shape: the bare chain hung off frame 0's entry.
        let mut rig = Rig::new();
        let mut buffer = [0u8; 8 + 18];
        rig.build(&get_descriptor(&mut buffer));
        rig.frame_list[0] = qh::chain_bus(TDS_BUS) | td::ENTRY_TD;
        let mut sim = rig.sim();
        sim.set_naks(1);
        sim.run_frame();
        let pids: Vec<u32> = sim.retired.iter().map(|token| token & 0xFF).collect();
        drop(sim);
        assert_eq!(
            pids,
            [td::PID_SETUP, td::PID_OUT],
            "STATUS ran before the DATA stage"
        );
        assert!(!td::is_retired(rig.td(1).control));
    }

    /// A stall stops a queue (the element pointer stays on the stalled TD, the TDs after it
    /// never run, frame after frame), where a bare chain runs on past it.
    #[test]
    fn a_stall_stops_a_queue_but_not_a_bare_chain() {
        let urb = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0x5A; 768]),
        };
        let mut rig = Rig::new();
        let pending = rig.build(&urb);
        qh::link(&mut rig.tds, TDS_BUS, &pending);
        let mut sim = rig.sim();
        sim.set_fault(Some(Fault::Stall));
        for _ in 0..5 {
            sim.run_frame();
        }
        assert_eq!(sim.retired.len(), 1, "only the stalled TD ran");
        drop(sim);
        assert_ne!(rig.td(0).control & td::CTL_STALLED, 0);
        assert!(!td::is_retired(rig.td(1).control) && !td::is_retired(rig.td(2).control));
        assert_eq!(
            qh::element(&rig.tds[qh::QH_BULK]),
            qh::chain_bus(TDS_BUS),
            "the element pointer stays on the stalled TD"
        );

        let mut rig = Rig::new();
        rig.build(&urb);
        rig.frame_list[0] = qh::chain_bus(TDS_BUS) | td::ENTRY_TD;
        let mut sim = rig.sim();
        sim.set_fault(Some(Fault::Stall));
        sim.run_frame();
        assert_eq!(sim.retired.len(), 3, "the bare chain ran on past the stall");
    }

    /// A short packet on an IN TD with SPD stops the queue, so the next response (a mass-storage
    /// CSW) is left for the next transfer; without SPD the queue goes on; a bare chain reads
    /// the CSW into the TD after the short one.
    #[test]
    fn a_short_packet_stops_a_queue_with_spd_and_leaves_the_next_response() {
        let mut buffer = [0u8; 512];
        let urb = Urb {
            address: 1,
            endpoint: 0x81,
            transfer: Transfer::In(&mut buffer),
        };
        let csw = [0x55, 0x53, 0x42, 0x53, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        let run = |rig: &mut Rig, pending: Option<&transfer::Pending>| {
            if let Some(pending) = pending {
                qh::link(&mut rig.tds, TDS_BUS, pending);
            }
            let mut sim = rig.sim();
            sim.queue_response(&[0xDA; 100]);
            sim.queue_response(&csw);
            sim.run_frame();
            sim.run_frame();
            sim.responses.len()
        };

        let mut rig = Rig::new();
        let pending = rig.build(&urb);
        assert_eq!(run(&mut rig, Some(&pending)), 1, "the CSW is still queued");
        assert!(
            !td::is_retired(rig.td(1).control),
            "the TD after the short one never ran"
        );
        let done = qh::poll(&mut rig.tds, TDS_BUS, &pending).expect("stopped short");
        assert_eq!(done.completion.transferred, 100);

        // Without SPD the short TD completes the queue's step and the next TD runs on.
        let mut rig = Rig::new();
        let pending = rig.build(&urb);
        rig.tds[qh::QH_SLOTS].control &= !td::CTL_SPD;
        assert_eq!(run(&mut rig, Some(&pending)), 0, "the CSW was swallowed");

        // The bare chain swallows it the same way.
        let mut rig = Rig::new();
        rig.build(&urb);
        rig.frame_list[0] = qh::chain_bus(TDS_BUS) | td::ENTRY_TD;
        assert_eq!(run(&mut rig, None), 0, "the CSW was swallowed");
        assert_eq!(&rig.data[256..269], &csw, "into the second TD's buffer");
    }
}
