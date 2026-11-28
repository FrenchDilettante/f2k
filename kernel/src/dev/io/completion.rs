//! The requests' lives: IoCallDriver, IofCompleteRequest's walk back up the stack locations, and
//! the sender's wait, over the [`Packets`] seam (the kernel's memory on target, fakes in the
//! tests).

use core::mem::size_of;

use crate::dev::ntddk::{
    IoStackLocation,
    Irp,
    SL_INVOKE_ON_CANCEL,
    SL_INVOKE_ON_ERROR,
    SL_INVOKE_ON_SUCCESS,
    SL_PENDING_RETURNED,
};
use crate::status::*;

/// The priority increment of a completion that grants none (IO_NO_INCREMENT): the I/O manager's
/// own completions'.
pub const IO_NO_INCREMENT: i8 = 0;

/// Where a request's IRP is in its life, as the I/O manager keeps it beside the IRP (Windows 2000
/// reads the same from the IRP's PendingReturned, its Tail.Overlay.Thread and the file object's
/// event).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Progress {
    /// Sent down, not completed yet: in its dispatch routine, or held pending by its driver.
    Sent,
    /// Its sender waits for its completion: the dispatch routine left it pending.
    Awaited,
    /// Its sender is gone (a termination ended the wait): its completion retires it, its buffers
    /// with it, as Windows 2000's completion of an IRP its thread left behind does.
    Orphaned,
    /// Completed: its locations walked back up, no completion routine keeping it. Its sender takes
    /// the outcome and gives it back.
    Completed,
}

/// What a request came back with: the status its sender reports (the dispatch routine's, or the
/// IRP's once its sender waited for it), and the IRP's I/O status.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Outcome {
    pub returned: NtStatus,
    pub status: NtStatus,
    pub information: u32,
}

/// What a dispatch routine left: its status, and whether the IRP came back completed (else its
/// driver holds it, pending, or a completion routine kept it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Dispatched {
    pub returned: NtStatus,
    pub completed: bool,
}

/// What the requests' lives reach through: the IRPs' memory, the drivers' routines, and their
/// senders' waits (the kernel's own on target; a test's fakes on the host).
pub trait Packets {
    /// The IRP at `irp`.
    fn irp(&mut self, irp: u32) -> &mut Irp;
    /// Its stack location `number` (1 to its StackCount; the IRP's CurrentLocation names one).
    fn location(&mut self, irp: u32, number: i8) -> &mut IoStackLocation;
    /// Its progress changed by `change` at once, no completion between the read and the write:
    /// the progress it had.
    fn transition(&mut self, irp: u32, change: fn(Progress) -> Progress) -> Progress;
    /// The dispatch routine at `entry` called: DriverDispatch(DeviceObject, Irp).
    fn dispatch(&mut self, entry: u32, device: u32, irp: u32) -> NtStatus;
    /// The completion routine at `routine` called: IoCompletion(DeviceObject, Irp, Context).
    fn completion(&mut self, routine: u32, device: u32, irp: u32, context: u32) -> NtStatus;
    /// Its waiting sender woken with the priority increment `boost`: the IRP completed.
    fn wake(&mut self, irp: u32, boost: i8);
    /// An orphaned IRP's end: its block and what it holds given back.
    fn retire(&mut self, irp: u32);
}

/// IoCallDriver: the IRP moved down to its next stack location, which names `device`, and handed
/// to the dispatch routine at `entry`. The IRP came back completed when its progress says so,
/// whatever the routine returned: a driver that left it pending, or a completion routine that kept
/// it (STATUS_MORE_PROCESSING_REQUIRED), holds it until it completes it.
pub fn call<P: Packets>(packets: &mut P, irp: u32, device: u32, entry: u32) -> Dispatched {
    let packet = packets.irp(irp);
    packet.current_location -= 1;
    packet.current_stack_location = packet
        .current_stack_location
        .wrapping_sub(size_of::<IoStackLocation>() as u32);
    let number = packet.current_location;
    packets.location(irp, number).device_object = device;
    let returned = packets.dispatch(entry, device, irp);
    let completed = packets.transition(irp, |progress| progress) == Progress::Completed;
    Dispatched {
        returned,
        completed,
    }
}

/// IofCompleteRequest (IopfCompleteRequest): the locations walked back up from the current one,
/// PendingReturned carried up, each completion routine run when its Control asks (on success, on
/// an error or warning, on a cancel); STATUS_MORE_PROCESSING_REQUIRED stops the walk, the IRP the
/// routine's to complete again. Past the top the IRP is completed: its waiting sender woken with
/// the driver's PriorityBoost `boost` (IO_KEYBOARD_INCREMENT's 6, ...), an orphan retired.
pub fn complete_request<P: Packets>(packets: &mut P, irp: u32, boost: i8) {
    loop {
        let packet = packets.irp(irp);
        let (number, stack_count) = (packet.current_location, packet.stack_count);
        if number > stack_count {
            break;
        }
        let location = *packets.location(irp, number);
        let packet = packets.irp(irp);
        packet.current_location += 1;
        packet.current_stack_location = packet
            .current_stack_location
            .wrapping_add(size_of::<IoStackLocation>() as u32);
        let pending = location.control & SL_PENDING_RETURNED != 0;
        packet.pending_returned = u8::from(pending);
        let success = NtStatus(packet.io_status_status as u32).is_success();
        let wanted = if success {
            SL_INVOKE_ON_SUCCESS
        } else {
            SL_INVOKE_ON_ERROR
        } | if packet.cancel != 0 {
            SL_INVOKE_ON_CANCEL
        } else {
            0
        };
        let above = number + 1;
        if location.completion_routine != 0 && location.control & wanted != 0 {
            let upper = if above <= stack_count {
                packets.location(irp, above).device_object
            } else {
                0
            };
            let status =
                packets.completion(location.completion_routine, upper, irp, location.context);
            if status == STATUS_MORE_PROCESSING_REQUIRED {
                return;
            }
        } else if pending && above <= stack_count {
            // IoMarkIrpPending for the location above, which has no routine to do it.
            packets.location(irp, above).control |= SL_PENDING_RETURNED;
        }
    }
    let before = packets.transition(irp, |progress| match progress {
        Progress::Sent | Progress::Awaited => Progress::Completed,
        other => other,
    });
    match before {
        Progress::Awaited => packets.wake(irp, boost),
        Progress::Orphaned => packets.retire(irp),
        // Completed inside its dispatch (its sender reads it on the dispatch's return), or by a
        // routine that kept it and completes it again past the top.
        Progress::Sent | Progress::Completed => {}
    }
}

/// The sender's wait begins: true when the IRP completed already (no wait), else it is marked
/// awaited, and its completion wakes the sender.
pub fn await_completion<P: Packets>(packets: &mut P, irp: u32) -> bool {
    let before = packets.transition(irp, |progress| match progress {
        Progress::Sent => Progress::Awaited,
        other => other,
    });
    before == Progress::Completed
}

/// The sender's wait ended without the completion (a termination): true when the IRP is left to
/// its completion, orphaned; false when it completed meanwhile, the sender's to take back.
pub fn abandon<P: Packets>(packets: &mut P, irp: u32) -> bool {
    let before = packets.transition(irp, |progress| match progress {
        Progress::Awaited => Progress::Orphaned,
        other => other,
    });
    before != Progress::Completed
}

/// A completed IRP's outcome, as its sender reports it: the dispatch routine's status when the
/// routine returned the IRP completed; the IRP's own when it was left pending and its sender
/// waited (a synchronous request's status is then its final one, as Windows 2000's
/// IopSynchronousServiceTail reads it from the file object).
pub fn outcome<P: Packets>(packets: &mut P, irp: u32, dispatched: Dispatched) -> Outcome {
    let packet = packets.irp(irp);
    let status = NtStatus(packet.io_status_status as u32);
    Outcome {
        returned: if dispatched.completed && dispatched.returned != STATUS_PENDING {
            dispatched.returned
        } else {
            status
        },
        status,
        information: packet.io_status_information,
    }
}

#[cfg(test)]
mod tests {
    use rtl::testing::wide;

    use super::*;
    use crate::dev::io::{normalize, Claim, Entry, Namespace, ObName, Stacks};

    fn named(text: &str) -> ObName {
        normalize(&wide(text)).unwrap()
    }

    /// A fake driver's routine: a dispatch routine (device, IRP) or a completion routine
    /// (device, IRP, context), by its index plus one as its address.
    type Routine = fn(&mut Fake, u32, u32, u32) -> NtStatus;

    /// IRPs in a table (an IRP's address its index), the fake drivers' routines, and what the
    /// I/O manager did: the senders it woke, the orphans it retired, the IRPs the drivers hold.
    struct Fake {
        irps: std::vec::Vec<(Irp, [IoStackLocation; 4], Progress)>,
        routines: std::vec::Vec<Routine>,
        held: std::vec::Vec<u32>,
        woken: std::vec::Vec<u32>,
        boosts: std::vec::Vec<i8>,
        retired: std::vec::Vec<u32>,
        completions: std::vec::Vec<(u32, u32)>,
        /// The drivers' stacks, the thread running, the names, and what its opens reached.
        stacks: Stacks,
        thread: u32,
        names: Namespace,
        opened: std::vec::Vec<(Claim, u32)>,
    }

    impl Fake {
        fn new(routines: &[Routine]) -> Fake {
            Fake {
                irps: std::vec::Vec::new(),
                routines: routines.to_vec(),
                held: std::vec::Vec::new(),
                woken: std::vec::Vec::new(),
                boosts: std::vec::Vec::new(),
                retired: std::vec::Vec::new(),
                completions: std::vec::Vec::new(),
                stacks: Stacks::new(),
                thread: 1,
                names: Namespace::new(),
                opened: std::vec::Vec::new(),
            }
        }

        /// A fresh IRP of `stack_count` locations, before IoCallDriver.
        fn make(&mut self, stack_count: i8) -> u32 {
            // SAFETY: the IRP is plain integers, all zero a valid one.
            let mut packet: Irp = unsafe { core::mem::zeroed() };
            packet.stack_count = stack_count;
            packet.current_location = stack_count + 1;
            self.irps
                .push((packet, [IoStackLocation::default(); 4], Progress::Sent));
            (self.irps.len() - 1) as u32
        }

        /// The progress of the IRP at `irp`.
        fn progress(&self, irp: u32) -> Progress {
            self.irps[irp as usize].2
        }

        /// The IRP's I/O status set, and the IRP completed (IoCompleteRequest) with no boost.
        fn finish(&mut self, irp: u32, status: NtStatus, information: u32) {
            self.finish_boosted(irp, status, information, IO_NO_INCREMENT);
        }

        /// [`Fake::finish`] with the PriorityBoost `boost`.
        fn finish_boosted(&mut self, irp: u32, status: NtStatus, information: u32, boost: i8) {
            let packet = self.irp(irp);
            packet.io_status_status = status.0 as i32;
            packet.io_status_information = information;
            complete_request(self, irp, boost);
        }

        /// The IRP's current location marked pending (IoMarkIrpPending).
        fn mark_pending(&mut self, irp: u32) {
            let number = self.irp(irp).current_location;
            self.location(irp, number).control |= SL_PENDING_RETURNED;
        }
    }

    impl Packets for Fake {
        fn irp(&mut self, irp: u32) -> &mut Irp {
            &mut self.irps[irp as usize].0
        }

        fn location(&mut self, irp: u32, number: i8) -> &mut IoStackLocation {
            &mut self.irps[irp as usize].1[number as usize - 1]
        }

        fn transition(&mut self, irp: u32, change: fn(Progress) -> Progress) -> Progress {
            let progress = &mut self.irps[irp as usize].2;
            let before = *progress;
            *progress = change(before);
            before
        }

        fn dispatch(&mut self, entry: u32, device: u32, irp: u32) -> NtStatus {
            (self.routines[entry as usize - 1])(self, device, irp, 0)
        }

        fn completion(&mut self, routine: u32, device: u32, irp: u32, context: u32) -> NtStatus {
            self.completions.push((routine, device));
            (self.routines[routine as usize - 1])(self, device, irp, context)
        }

        fn wake(&mut self, irp: u32, boost: i8) {
            self.woken.push(irp);
            self.boosts.push(boost);
        }

        fn retire(&mut self, irp: u32) {
            self.retired.push(irp);
        }
    }

    /// Completes its IRP at once, 4 bytes moved.
    fn completes(fake: &mut Fake, _: u32, irp: u32, _: u32) -> NtStatus {
        fake.finish(irp, STATUS_SUCCESS, 4);
        STATUS_SUCCESS
    }

    /// Marks its IRP pending and holds it.
    fn pends(fake: &mut Fake, _: u32, irp: u32, _: u32) -> NtStatus {
        fake.mark_pending(irp);
        fake.held.push(irp);
        STATUS_PENDING
    }

    /// The inverted call's second request: completes the IRP the driver held (its answer, 8
    /// bytes), then its own.
    fn answers_the_held(fake: &mut Fake, _: u32, irp: u32, _: u32) -> NtStatus {
        let held = fake.held.pop().expect("a request held");
        fake.finish(held, STATUS_SUCCESS, 8);
        fake.finish(irp, STATUS_SUCCESS, 0);
        STATUS_SUCCESS
    }

    /// A completion routine that keeps its IRP (to complete it again later).
    fn keeps(fake: &mut Fake, _: u32, irp: u32, _: u32) -> NtStatus {
        fake.held.push(irp);
        STATUS_MORE_PROCESSING_REQUIRED
    }

    /// A completion routine that lets its IRP go on up.
    fn lets_go(_: &mut Fake, _: u32, _: u32, _: u32) -> NtStatus {
        STATUS_SUCCESS
    }

    /// A dispatch routine that opens a device by its name (as a driver's ZwCreateFile does): the
    /// open's claim on the stacks and the device it reaches; then completes its own request.
    fn opens_a_device(fake: &mut Fake, _: u32, irp: u32, _: u32) -> NtStatus {
        let claim = fake.stacks.claim(fake.thread);
        let units: std::vec::Vec<u16> = "\\??\\Other".encode_utf16().collect();
        let device = match fake.names.resolve(&units) {
            Some(Ok(resolved)) => resolved.device,
            _ => 0,
        };
        fake.opened.push((claim, device));
        fake.finish(irp, STATUS_SUCCESS, 0);
        STATUS_SUCCESS
    }

    const COMPLETES: u32 = 1;
    const PENDS: u32 = 2;
    const ANSWERS: u32 = 3;
    const KEEPS: u32 = 4;
    const LETS_GO: u32 = 5;
    const OPENS: u32 = 6;
    const DEVICE: u32 = 0xD0;

    fn fake() -> Fake {
        Fake::new(&[
            completes,
            pends,
            answers_the_held,
            keeps,
            lets_go,
            opens_a_device,
        ])
    }

    /// A request its driver completes in its dispatch routine comes back completed, with the
    /// routine's status: its sender neither waits nor is woken.
    #[test]
    fn a_request_completed_in_its_dispatch_comes_back_completed() {
        let mut fake = fake();
        let irp = fake.make(1);
        let dispatched = call(&mut fake, irp, DEVICE, COMPLETES);
        assert_eq!(
            dispatched,
            Dispatched {
                returned: STATUS_SUCCESS,
                completed: true
            }
        );
        assert_eq!(fake.location(irp, 1).device_object, DEVICE);
        assert_eq!(
            outcome(&mut fake, irp, dispatched),
            Outcome {
                returned: STATUS_SUCCESS,
                status: STATUS_SUCCESS,
                information: 4
            }
        );
        assert!(fake.woken.is_empty() && fake.retired.is_empty());
    }

    /// The completer's PriorityBoost goes to its waiting sender's wake, as IofCompleteRequest's
    /// does on Windows 2000 (a keyboard driver's IO_KEYBOARD_INCREMENT, 6, here).
    #[test]
    fn a_completion_wakes_its_sender_with_the_completers_boost() {
        let mut fake = fake();
        let irp = fake.make(1);
        let dispatched = call(&mut fake, irp, DEVICE, PENDS);
        assert!(!dispatched.completed);
        assert!(!await_completion(&mut fake, irp));
        fake.finish_boosted(irp, STATUS_SUCCESS, 0, 6);
        assert_eq!(fake.woken, [irp]);
        assert_eq!(fake.boosts, [6]);
    }

    /// A request its driver leaves pending stays its driver's: not completed, so its sender
    /// waits, keeping what the IRP points to; the completion, from another request, wakes it, and
    /// its status is the IRP's, not STATUS_PENDING.
    #[test]
    fn a_pending_request_is_waited_for_until_another_completes_it() {
        let mut fake = fake();
        let first = fake.make(1);
        let dispatched = call(&mut fake, first, DEVICE, PENDS);
        assert_eq!(
            dispatched,
            Dispatched {
                returned: STATUS_PENDING,
                completed: false
            }
        );
        assert!(!await_completion(&mut fake, first));
        assert_eq!(fake.progress(first), Progress::Awaited);
        // The inverted call: the second request's dispatch completes the first.
        let second = fake.make(1);
        assert!(call(&mut fake, second, DEVICE, ANSWERS).completed);
        assert_eq!(fake.woken, [first]);
        assert!(fake.retired.is_empty());
        assert_eq!(fake.progress(first), Progress::Completed);
        assert_eq!(fake.irp(first).pending_returned, 1);
        assert_eq!(
            outcome(&mut fake, first, dispatched),
            Outcome {
                returned: STATUS_SUCCESS,
                status: STATUS_SUCCESS,
                information: 8
            }
        );
    }

    /// A pending request completed before its sender begins waiting is not waited for, and
    /// wakes no one.
    #[test]
    fn a_request_completed_before_the_wait_is_not_waited_for() {
        let mut fake = fake();
        let irp = fake.make(1);
        assert!(!call(&mut fake, irp, DEVICE, PENDS).completed);
        fake.finish(irp, STATUS_SUCCESS, 0);
        assert!(await_completion(&mut fake, irp));
        assert!(fake.woken.is_empty());
    }

    /// A sender whose wait a termination ends leaves its IRP to the driver: the completion
    /// retires it (and what it owns) instead of waking anyone. Once completed, it is the
    /// sender's again.
    #[test]
    fn an_abandoned_request_is_retired_by_its_completion() {
        let mut fake = fake();
        let irp = fake.make(1);
        assert!(!call(&mut fake, irp, DEVICE, PENDS).completed);
        assert!(!await_completion(&mut fake, irp));
        assert!(abandon(&mut fake, irp));
        assert_eq!(fake.progress(irp), Progress::Orphaned);
        assert!(fake.retired.is_empty());
        fake.finish(irp, STATUS_CANCELLED, 0);
        assert_eq!(fake.retired, [irp]);
        assert!(fake.woken.is_empty());

        let late = fake.make(1);
        assert!(!call(&mut fake, late, DEVICE, PENDS).completed);
        assert!(!await_completion(&mut fake, late));
        fake.finish(late, STATUS_SUCCESS, 0);
        assert!(!abandon(&mut fake, late));
        assert_eq!(fake.progress(late), Progress::Completed);
    }

    /// A completion routine at the top location that keeps its IRP
    /// (STATUS_MORE_PROCESSING_REQUIRED): every location is walked, but the IRP is not
    /// completed, so its sender waits; the routine's own completion later ends it.
    #[test]
    fn a_routine_keeping_the_irp_at_the_top_leaves_it_uncompleted() {
        let mut fake = fake();
        let irp = fake.make(1);
        {
            let top = fake.location(irp, 1);
            top.completion_routine = KEEPS;
            top.control = SL_INVOKE_ON_SUCCESS;
        }
        let dispatched = call(&mut fake, irp, DEVICE, COMPLETES);
        assert_eq!(fake.held, [irp]);
        assert!(fake.irp(irp).current_location > fake.irp(irp).stack_count);
        assert!(!dispatched.completed);
        assert!(!await_completion(&mut fake, irp));
        // The routine's owner completes it again: past the top already, so it is completed.
        complete_request(&mut fake, irp, IO_NO_INCREMENT);
        assert_eq!(fake.woken, [irp]);
        assert_eq!(
            outcome(&mut fake, irp, dispatched),
            Outcome {
                returned: STATUS_SUCCESS,
                status: STATUS_SUCCESS,
                information: 4
            }
        );
    }

    /// The walk runs a routine as its Control asks: on success, on an error or a warning (not
    /// NT_SUCCESS), on a cancel whatever the status; it hands the routine the device above (none
    /// past the top), and carries a pending mark up past a location without a routine.
    #[test]
    fn completion_routines_run_as_their_control_asks() {
        let run = |status: NtStatus, cancel: bool, control: u8| {
            let mut fake = fake();
            let irp = fake.make(2);
            fake.location(irp, 2).device_object = 0xA2;
            fake.irp(irp).current_location = 1;
            fake.irp(irp).cancel = u8::from(cancel);
            {
                let lower = fake.location(irp, 1);
                lower.completion_routine = LETS_GO;
                lower.control = control;
            }
            fake.finish(irp, status, 0);
            fake.completions
        };
        assert_eq!(
            run(STATUS_SUCCESS, false, SL_INVOKE_ON_SUCCESS),
            [(LETS_GO, 0xA2)]
        );
        assert!(run(STATUS_SUCCESS, false, SL_INVOKE_ON_ERROR).is_empty());
        assert_eq!(
            run(STATUS_BUFFER_OVERFLOW, false, SL_INVOKE_ON_ERROR),
            [(LETS_GO, 0xA2)]
        );
        assert_eq!(
            run(STATUS_SUCCESS, true, SL_INVOKE_ON_CANCEL),
            [(LETS_GO, 0xA2)]
        );
        assert_eq!(
            run(STATUS_CANCELLED, true, SL_INVOKE_ON_ERROR),
            [(LETS_GO, 0xA2)]
        );
        assert!(run(STATUS_CANCELLED, false, SL_INVOKE_ON_CANCEL).is_empty());

        // The top location's routine, run on an error: no device above it, and past it the IRP
        // is completed.
        let mut alone = fake();
        let irp = alone.make(1);
        alone.irp(irp).current_location = 1;
        {
            let top = alone.location(irp, 1);
            top.completion_routine = LETS_GO;
            top.control = SL_INVOKE_ON_ERROR;
        }
        alone.finish(irp, STATUS_CANCELLED, 0);
        assert_eq!(alone.completions, [(LETS_GO, 0)]);
        assert_eq!(alone.progress(irp), Progress::Completed);

        // The lower location marked pending, no routine: the mark goes up to the upper one.
        let mut fake = fake();
        let irp = fake.make(2);
        fake.irp(irp).current_location = 1;
        fake.location(irp, 1).control = SL_PENDING_RETURNED;
        fake.finish(irp, STATUS_SUCCESS, 0);
        assert_ne!(fake.location(irp, 2).control & SL_PENDING_RETURNED, 0);
        assert_eq!(fake.irp(irp).pending_returned, 1);
        assert_eq!(fake.progress(irp), Progress::Completed);
    }

    /// A dispatch routine that re-enters the I/O manager, opening a device by its name, runs the
    /// open on its own stack (where the one shared lock across the dispatch waited for itself);
    /// another thread's open meanwhile takes another stack.
    #[test]
    fn a_dispatch_reentering_the_io_manager_runs_on_its_own_stack() {
        let mut fake = fake();
        let other = named("\\Device\\Other");
        fake.names.insert(&other, Entry::Device(0x2000)).unwrap();
        fake.names
            .insert(&named("\\??\\Other"), Entry::Link(other))
            .unwrap();
        assert_eq!(fake.stacks.claim(fake.thread), Claim::Took(0));
        let irp = fake.make(1);
        assert!(call(&mut fake, irp, DEVICE, OPENS).completed);
        assert_eq!(fake.opened, [(Claim::Running(0), 0x2000)]);
        assert_eq!(fake.stacks.claim(2), Claim::Took(1));
        fake.stacks.give_up(0);
        assert!(!fake.stacks.runs(1));
    }
}
