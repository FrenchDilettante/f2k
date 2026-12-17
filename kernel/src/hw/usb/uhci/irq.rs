//! The controller's interrupt: the status acknowledge the service routine runs, and the vector and
//! level its interrupt object is built at.
//!
//! A UHCI function interrupts through its PCI INTx pin: a level-triggered line that other
//! functions may share (two controllers of one chipset commonly sit on one line). So the service
//! routine claims only what its own controller raised: it reads USBSTS, answers "not mine" when
//! no interrupt bit is set, and otherwise writes back exactly the interrupt bits it read
//! (write-1-to-clear), which drops the controller's request and leaves any event latched after the
//! read for the next interrupt. It touches no other register: the root-hub ports (UHCI raises no
//! interrupt on a port's connect or enable change, only Resume Detect, which is in USBSTS) and the
//! schedule belong to the thread side, which polls them. The acknowledge is one read and one
//! write of USBSTS, so it needs no lock against the thread side on any processor: the thread side
//! writes USBSTS only during bring-up, before the interrupt is enabled, and with the same
//! write-back-what-was-read rule.

use super::*;
use crate::dev::routing::LineVector;
use crate::interrupt::irql::Irql;

/// The USBSTS bits that raise the controller's interrupt and are write-1-to-clear: USBINT, the
/// USB error interrupt, Resume Detect, Host System Error and Host Controller Process Error. The
/// last two are raised whatever USBINTR enables. HCHalted (bit 5) is read-only and no request.
pub const STS_INTERRUPTS: u16 =
    STS_USBINT | STS_USBERR | STS_RESUME | STS_HOST_SYSTEM_ERROR | STS_PROCESS_ERROR;

/// Read the USBSTS of the controller at I/O `base` and acknowledge exactly the interrupt bits it
/// showed (write-1-to-clear); nothing is written when none is set. Returns the status read.
pub fn acknowledge<IO: Io>(io: &mut IO, base: u16) -> u16 {
    let status = io.read_word(base + USBSTS);
    let latched = status & STS_INTERRUPTS;
    if latched != 0 {
        io.out_word(base + USBSTS, latched);
    }
    status
}

/// Whether a status read shows the controller requesting an interrupt: false means the interrupt
/// on a shared line was another device's.
pub const fn is_interrupt(status: u16) -> bool {
    status & STS_INTERRUPTS != 0
}

/// The vector and IRQL a controller's interrupt object is built at: the HAL personality's own
/// answer for the line (HalGetInterruptVector's, [`crate::hal::query_line`]), so the object's
/// level is the one the personality runs the vector at — the 8259 formula under the standard PC,
/// the vector's priority class under the ACPI PC. None when the personality delivers no such line
/// (no answer, or the cascade line's vector 0): the controller is then left polled.
pub fn connection(answer: Option<LineVector>) -> Option<(u8, Irql)> {
    let answer = answer?;
    (answer.vector != 0).then_some((answer.vector, answer.irql))
}

impl<IO: Io> Uhci<'_, IO> {
    /// Clear the latched status bits that are set (USBSTS is write-1-to-clear): exactly the
    /// interrupt bits the read showed are written back ([`acknowledge`]), so an event latched
    /// between the read and the write stays latched. Returns the status read.
    pub fn clear_status(&mut self) -> u16 {
        acknowledge(&mut self.io, self.base)
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::super::port::{PORTSC_CCS, PORTSC_CSC};
    use super::super::sim::Sim;
    use super::*;
    use crate::dev::routing;
    use crate::hw::usb::{HostController, InterruptEvent};

    const BASE: u16 = 0xC000;

    /// The status writes the simulated controller saw.
    fn status_writes(sim: &Sim) -> Vec<u16> {
        sim.writes
            .iter()
            .filter(|&&(offset, _)| offset == USBSTS)
            .map(|&(_, value)| value)
            .collect()
    }

    /// The acknowledge writes back exactly the interrupt bits it read, not HCHalted and not the
    /// bits that were clear.
    #[test]
    fn the_acknowledge_writes_back_only_the_bits_read() {
        let mut sim = Sim::new(BASE);
        sim.regs[USBSTS as usize / 2] = STS_USBINT | STS_RESUME | STS_HCHALTED;
        let status = acknowledge(&mut &mut sim, BASE);
        assert_eq!(status, STS_USBINT | STS_RESUME | STS_HCHALTED);
        assert!(is_interrupt(status));
        assert_eq!(status_writes(&sim), [STS_USBINT | STS_RESUME]);
        assert_eq!(sim.regs[USBSTS as usize / 2], STS_HCHALTED, "acknowledged");
    }

    /// Nothing set (or only the read-only HCHalted): not this controller's interrupt, and nothing
    /// is written.
    #[test]
    fn a_quiet_status_is_not_mine_and_writes_nothing() {
        for quiet in [0, STS_HCHALTED] {
            let mut sim = Sim::new(BASE);
            sim.regs[USBSTS as usize / 2] = quiet;
            let status = acknowledge(&mut &mut sim, BASE);
            assert!(!is_interrupt(status), "{quiet:#x} is not a request");
            assert!(sim.writes.is_empty());
        }
    }

    /// A port space that latches `late` into USBSTS right after the status is read: an event the
    /// controller raises between the acknowledge's read and its write.
    struct LatchAfterRead<'a> {
        sim: &'a mut Sim,
        late: u16,
    }

    impl Io for LatchAfterRead<'_> {
        fn out(&mut self, port: u16, byte: u8) {
            self.sim.out(port, byte)
        }

        fn read(&mut self, port: u16) -> u8 {
            self.sim.read(port)
        }

        fn read_word(&mut self, port: u16) -> u16 {
            let value = self.sim.read_word(port);
            if port == BASE + USBSTS {
                self.sim.regs[USBSTS as usize / 2] |= core::mem::take(&mut self.late);
            }
            value
        }

        fn out_word(&mut self, port: u16, word: u16) {
            self.sim.out_word(port, word)
        }
    }

    /// An event latched between the read and the write survives the acknowledge, for the next
    /// interrupt to find.
    #[test]
    fn an_event_latched_after_the_read_stays_latched() {
        let mut sim = Sim::new(BASE);
        sim.regs[USBSTS as usize / 2] = STS_USBINT;
        let mut io = LatchAfterRead {
            sim: &mut sim,
            late: STS_USBERR,
        };
        assert_eq!(acknowledge(&mut io, BASE), STS_USBINT);
        assert_eq!(sim.regs[USBSTS as usize / 2], STS_USBERR, "still latched");
        assert_eq!(acknowledge(&mut &mut sim, BASE), STS_USBERR);
        assert_eq!(sim.regs[USBSTS as usize / 2], 0);
    }

    /// The seam's interrupt entry acknowledges the status alone: a port's change bits are left
    /// for the thread side, and PORTSC is never written from the interrupt path.
    #[test]
    fn the_interrupt_entry_never_touches_the_ports() {
        let mut sim = Sim::new(BASE);
        sim.regs[USBSTS as usize / 2] = STS_USBINT;
        sim.set_portsc(1, PORTSC_CCS | PORTSC_CSC);
        sim.set_portsc(2, PORTSC_CCS | PORTSC_CSC);
        let (event, change_kept) = {
            let mut uhci = Uhci::new(&mut sim, BASE);
            let event = HostController::handle_interrupt(&mut uhci);
            (event, uhci.port_status(1).connect_change())
        };
        assert_eq!(
            event,
            InterruptEvent {
                status: u32::from(STS_USBINT),
                changed_ports: 0,
            }
        );
        assert!(
            change_kept,
            "the connect change is the thread side's to see"
        );
        assert!(sim
            .writes
            .iter()
            .all(|&(offset, _)| offset != portsc(1) && offset != portsc(2)));
        assert_eq!(status_writes(&sim), [STS_USBINT]);

        // A quiet entry finds nothing and writes nothing.
        let before = sim.writes.len();
        let event = HostController::handle_interrupt(&mut Uhci::new(&mut sim, BASE));
        assert!(!is_interrupt(event.status as u16));
        assert_eq!(sim.writes.len(), before);
    }

    /// The object's vector and level are the personality's answer for the line: the standard PC's
    /// (line 11: vector 0x3B at IRQL 27 - 11), or an ACPI PC's allocated vector at its priority
    /// class's IRQL, whatever the 8259 formula would say. No answer, or the cascade line's vector
    /// 0, connects nothing.
    #[test]
    fn the_level_is_the_personalitys_answer_for_the_line() {
        assert_eq!(connection(routing::line_vector(11)), Some((0x3B, Irql(16))));
        let acpi = LineVector {
            vector: 0x61,
            irql: Irql(6),
            affinity: 1,
        };
        assert_eq!(connection(Some(acpi)), Some((0x61, Irql(6))));
        assert_ne!(Irql(6), routing::line_irql(11));
        assert_eq!(connection(None), None);
        assert_eq!(
            connection(routing::line_vector(routing::CASCADE_LINE)),
            None
        );
    }
}
