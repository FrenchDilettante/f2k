//! The simulated register file the host tests run the register machine over (shared with the
//! hub slice's tests): sixteen 16-bit registers at `base` (the I/O BAR4 block), with every
//! word/dword write logged. The simulated controller behaves as the real one does: it clears
//! USBCMD's HCRESET bit itself on the next read (unless `stuck_reset` holds it), a port reset
//! completes on the next read of the port's register (the reset bit clears, the enable bits
//! set), and a port status/control write is write-1-to-clear on its change bits.
//!
//! On top of the register file, the simulated controller runs the schedule: [`Sim::run_frame`]
//! walks the current frame's frame-list entry, follows the TD chain in the attached TD array,
//! retires each active TD (clearing its active bit, writing the actual length back into its
//! token, latching USBSTS when the TD carries IOC or faulted), and advances FRNUM. A scripted
//! [`Fault`] makes the next retired TD fail, so the tests can pin the error mapping.

use std::collections::VecDeque;
use std::vec::Vec;

use super::td::{self, Td};
use super::*;
use crate::hw::usb::{PORT_CHANGE_BITS, PORT_ENABLED, PORT_ENABLE_CHANGE, PORT_RESET};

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

/// The simulated bus memory the schedule runs in: raw views of the test's frame-list and TD
/// arrays, at their bus addresses, so the simulated controller walks them like the real one.
struct Schedule {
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

// The Sim is a host-test type whose schedule views point at the test's own arrays, valid for
// the Sim's whole lifetime; the tests are single-threaded, so the raw views may cross threads.
unsafe impl Send for Sim {}

pub struct Sim {
    pub base: u16,
    pub regs: [u16; 16],
    pub writes: Vec<(u16, u16)>,
    pub stuck_reset: bool,
    sched: Option<Schedule>,
    fault: Option<Fault>,
    /// The actual length the simulated device moves on the next DATA TD (None = the full
    /// max length; a short packet writes back fewer bytes than the TD's max length).
    short_packet: Option<u32>,
    /// The responses the simulated device sends back on the IN DATA TDs, in order: each retired
    /// IN data-stage TD consumes the next one and gets its bytes written into the TD's buffer.
    responses: VecDeque<Vec<u8>>,
}

// The schedule's raw views are test-only: the test owns the arrays for the Sim's whole
// lifetime, hands them over with `attach_schedule`, and touches them directly only after both
// the Sim and the controller borrowing it are dropped.
impl Sim {
    pub fn new(base: u16) -> Self {
        Sim {
            base,
            regs: [0; 16],
            writes: Vec::new(),
            stuck_reset: false,
            sched: None,
            fault: None,
            short_packet: None,
            responses: VecDeque::new(),
        }
    }

    /// Preload one root-hub port's status/control register.
    pub fn set_portsc(&mut self, port: u8, value: u16) {
        self.regs[portsc(port) as usize / 2] = value;
    }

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
            if !td::is_retired(td.control) && !self.retire(td) {
                // A faulted TD retires with its error bit and stops the chain.
                break;
            }
            link = td.link;
        }
    }

    /// Retire one active TD: clear the active bit, write the actual length back into the
    /// token, and latch USBSTS (the error interrupt on a fault, the IOC interrupt on a clean
    /// retire of an IOC TD). An IN data-stage TD also gets the next queued device response
    /// written into its buffer, as the real device's data lands in the TD's buffer pointer.
    /// False when the TD faulted and the chain stops there.
    fn retire(&mut self, td: &mut Td) -> bool {
        let mut control = td.control & !td::CTL_ACTIVE;
        let maxlen = td::maxlen_field(td.token);
        if maxlen != td::MAXLEN_ZERO {
            // The actual length: the queued device response, else the scripted short packet,
            // else the full max length.
            let mut actual = self.short_packet.take().unwrap_or(maxlen + 1);
            if td.token & 0xFF == td::PID_IN {
                if let Some(response) = self.responses.pop_front() {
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
            let field = if actual == 0 {
                td::MAXLEN_ZERO
            } else {
                actual - 1
            };
            td.token = (td.token & !(td::TOKEN_MAXLEN_MASK << td::TOKEN_MAXLEN_SHIFT))
                | (field << td::TOKEN_MAXLEN_SHIFT);
        }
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

    fn index(&self, port: u16) -> usize {
        ((port - self.base) / 2) as usize
    }

    fn is_portsc(&self, port: u16) -> bool {
        port >= self.base + PORTSC
    }
}

impl Io for Sim {
    fn out(&mut self, port: u16, byte: u8) {
        let index = self.index(port);
        let shift = (port & 1) * 8;
        self.regs[index] = (self.regs[index] & !(0xFF << shift)) | ((byte as u16) << shift);
    }

    fn read(&mut self, port: u16) -> u8 {
        (self.regs[self.index(port)] >> ((port & 1) * 8)) as u8
    }

    fn read_word(&mut self, port: u16) -> u16 {
        let index = self.index(port);
        // The controller clears the reset bit itself once the reset completes.
        if port == self.base + USBCMD && !self.stuck_reset {
            self.regs[0] &= !CMD_HCRESET;
        }
        if self.is_portsc(port) && self.regs[index] & PORT_RESET != 0 {
            // The port reset completes: the reset bit clears, the enable bits set.
            self.regs[index] &= !PORT_RESET;
            self.regs[index] |= PORT_ENABLED | PORT_ENABLE_CHANGE;
        }
        self.regs[index]
    }

    fn out_word(&mut self, port: u16, word: u16) {
        self.writes.push((port - self.base, word));
        let index = self.index(port);
        if self.is_portsc(port) {
            // A port status/control write is write-1-to-clear on its change bits.
            self.regs[index] =
                (self.regs[index] & PORT_CHANGE_BITS & !word) | (word & !PORT_CHANGE_BITS);
        } else if port == self.base + USBSTS {
            // The status register is write-1-to-clear as a whole.
            self.regs[index] &= !word;
        } else {
            self.regs[index] = word;
        }
    }

    fn read_dword(&mut self, port: u16) -> u32 {
        let index = self.index(port);
        u32::from(self.regs[index]) | (u32::from(self.regs[index + 1]) << 16)
    }

    fn out_dword(&mut self, port: u16, value: u32) {
        let index = self.index(port);
        self.writes.push((port - self.base, value as u16));
        self.writes
            .push((port - self.base + 2, (value >> 16) as u16));
        self.regs[index] = value as u16;
        self.regs[index + 1] = (value >> 16) as u16;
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
        let mut tds = [
            Td {
                link: td::link(0x1010, true),
                token: td::token(td::PID_IN, 1, 0, false, td::MAXLEN_ZERO),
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
    /// a short packet writes the actual length back into the token.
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

        // A short packet: the token's max-length field reads back actual - 1.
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
        assert_eq!(td::actual_len(sim.td(0).token), 5);
    }
}
