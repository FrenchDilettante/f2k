//! The wait for a submitted transfer, shared by every caller of the [`HostController`] seam (the
//! enumeration's and hub class's control transfers, the mass-storage pipes' bulk ones): poll for
//! the completion, and when it has not come within a time bound, cancel the transfer so the
//! controller stays usable, and report [`CompletionStatus::TimedOut`].
//!
//! The bound is time, not a count of polls: between two polls the wait goes through the
//! controller's own clock ([`HostController::delay_us`]: the performance counter on target, the
//! simulated time in the host tests), [`POLL_INTERVAL_US`] at a time, and the time waited is
//! the sum of those delays. Each delay is at least what it asks for, so the transfer is never
//! given up early; the polls themselves (a few register and memory reads each) come on top, so
//! the wall time to a timeout is the bound plus a small fraction.
//!
//! The bounds:
//!
//! - [`CONTROL_TIMEOUT_US`], 5 s, for a whole control transfer: USB 2.0 §9.2.6.4 lets a device take
//!   up to 500 ms for each data packet of a standard request and 50 ms for its status stage, and
//!   §9.2.6.1 bounds any request at 5 s; one generous bound covers them all (the enumeration's
//!   standard requests and the hub class's requests alike).
//! - [`BULK_TIMEOUT_US`], 10 s, for one bulk transfer (a CBW, a data stage chunk or a CSW of the
//!   bulk-only transport, which sets no time of its own): Windows 2000's disk class driver gives a
//!   disk command 10 s by default (classpnp's `SCSI_DISK_TIMEOUT`, the `TimeOutValue` value), long
//!   enough for a flash device busy committing a write.
//!
//! The wait busy-waits: it holds whatever its caller holds (the registry slot's spin lock, the
//! LUN's gate) for up to the bound.

use super::{Completion, CompletionStatus, HostController, Urb, UrbError};

/// The time bound of one control transfer, in µs: 5 s (USB 2.0 §9.2.6.1/§9.2.6.4).
pub const CONTROL_TIMEOUT_US: u32 = 5_000_000;
/// The time bound of one bulk transfer, in µs: 10 s (Windows 2000's default disk command time).
pub const BULK_TIMEOUT_US: u32 = 10_000_000;
/// Between two polls of the outstanding transfer, in µs: a twentieth of a frame, so a
/// completion is seen soon after the frame that retired it.
pub const POLL_INTERVAL_US: u32 = 50;

/// Submit `urb`. A controller that reports a transfer already outstanding holds an orphan —
/// every caller polls its transfer to its completion or cancels it, holding the controller
/// throughout — so the orphan is cancelled and the submission made once more. Any other
/// refusal is returned as it is.
pub fn submit<HC: HostController + ?Sized>(
    controller: &mut HC,
    urb: &Urb<'_>,
) -> Result<(), UrbError> {
    match controller.submit(urb) {
        Err(UrbError::Busy) => {
            crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: a stale transfer was outstanding on the controller: cancelled"
            );
            controller.cancel();
            controller.submit(urb)
        }
        other => other,
    }
}

/// Wait for the outstanding transfer's completion for at most `timeout_us` of the controller's
/// clock: poll it, running `pump` (the host tests drive the simulated controller's frames
/// through it; the target's does nothing) and waiting [`POLL_INTERVAL_US`] between polls.
/// `in_dest` is the IN copy-back destination handed to every poll. The completion as the
/// controller reported it; or, when the bound ran out, the transfer cancelled
/// ([`HostController::cancel`]: the controller takes the next transfer) and its completion
/// reported as [`CompletionStatus::TimedOut`], with the bytes confirmed moved before the cancel.
pub fn await_completion<HC: HostController + ?Sized>(
    controller: &mut HC,
    in_dest: &mut [u8],
    timeout_us: u32,
    pump: &mut dyn FnMut(&mut HC),
) -> Completion {
    let mut waited = 0u32;
    loop {
        if let Some(completion) = controller.poll_completion(in_dest) {
            return completion;
        }
        if waited >= timeout_us {
            let abandoned = controller.cancel().unwrap_or(Completion {
                address: 0,
                endpoint: 0,
                status: CompletionStatus::Cancelled,
                transferred: 0,
            });
            crate::klog!(
                Debug,
                "usb",
                sos,
                "usb: address {} endpoint {:#04x}: no completion in {} ms, cancelled",
                abandoned.address,
                abandoned.endpoint,
                timeout_us / 1_000
            );
            return Completion {
                status: CompletionStatus::TimedOut,
                ..abandoned
            };
        }
        pump(controller);
        controller.delay_us(POLL_INTERVAL_US);
        waited = waited.saturating_add(POLL_INTERVAL_US);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::boxed::Box;

    use super::*;
    use crate::hw::usb::uhci::sim::Sim;
    use crate::hw::usb::uhci::td::Td;
    use crate::hw::usb::uhci::{
        Uhci,
        CMD_RUN,
        DATA_BYTES,
        ENTRY_TERMINATE,
        FRAME_LIST_ENTRIES,
        TD_SLOTS,
        USBCMD,
    };
    use crate::hw::usb::Transfer;

    /// A running simulated controller over leaked schedule arrays: its waits run one frame per
    /// simulated millisecond, as the real controller's frames follow real time.
    pub(crate) fn running(sim: &mut Sim) -> Uhci<'_, &mut Sim> {
        const TDS_BUS: u32 = 0x0060_1000;
        const DATA_BUS: u32 = 0x0060_2000;
        let frames = Box::leak(Box::new([ENTRY_TERMINATE; FRAME_LIST_ENTRIES]));
        let slots = Box::leak(Box::new([Td::default(); TD_SLOTS]));
        let staging = Box::leak(Box::new([0u8; DATA_BYTES]));
        sim.attach_schedule(frames, slots, TDS_BUS);
        sim.attach_data(staging, DATA_BUS);
        sim.regs[USBCMD as usize / 2] |= CMD_RUN;
        Uhci::with_schedule(
            sim,
            0xC000,
            0x0060_0000,
            frames,
            TDS_BUS,
            slots,
            DATA_BUS,
            staging,
        )
    }

    /// GET_DESCRIPTOR(device, 18) to `address`, submitted and awaited for the control bound.
    fn get_device_descriptor(uhci: &mut Uhci<'_, &mut Sim>, address: u8) -> Completion {
        let mut buffer = [0u8; 8 + 18];
        buffer[..8].copy_from_slice(&[0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 0x12, 0x00]);
        let urb = Urb {
            address,
            endpoint: 0x80,
            transfer: Transfer::In(&mut buffer),
        };
        submit(uhci, &urb).expect("accepted");
        await_completion(uhci, &mut buffer[8..], CONTROL_TIMEOUT_US, &mut |_| {})
    }

    /// A device that NAKs forever: the transfer times out after the control bound of simulated
    /// time (not a count of polls), is cancelled, and the very next transfers on the same
    /// controller — to another device, and to a bulk endpoint of the same one — complete.
    #[test]
    fn a_device_that_naks_forever_times_out_and_the_controller_stays_usable() {
        let mut sim = Sim::new(0xC000);
        sim.set_naks(u32::MAX);
        let mut uhci = running(&mut sim);
        let completion = get_device_descriptor(&mut uhci, 1);
        assert_eq!(completion.status, CompletionStatus::TimedOut);
        assert_eq!(completion.address, 1);
        let at = uhci.io_mut().now_us();
        let bound = u64::from(CONTROL_TIMEOUT_US);
        assert!(
            (bound..bound + u64::from(POLL_INTERVAL_US)).contains(&at),
            "timed out at {at} µs"
        );

        uhci.io_mut().set_naks(0);
        uhci.io_mut().queue_response(&[0x12; 18]);
        let completion = get_device_descriptor(&mut uhci, 2);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 18);

        uhci.io_mut().queue_response(&[0x34; 64]);
        let mut data = [0u8; 64];
        let urb = Urb {
            address: 1,
            endpoint: 0x81,
            transfer: Transfer::In(&mut data),
        };
        submit(&mut uhci, &urb).expect("accepted");
        let completion = await_completion(&mut uhci, &mut data, BULK_TIMEOUT_US, &mut |_| {});
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(data, [0x34; 64]);
    }

    /// A device that NAKs for two seconds — inside the bound — completes the transfer, about
    /// two seconds of simulated time after the submit.
    #[test]
    fn a_transfer_that_naks_within_the_bound_completes() {
        let mut sim = Sim::new(0xC000);
        sim.set_naks(2_000);
        sim.queue_response(&[0x12; 18]);
        let mut uhci = running(&mut sim);
        let completion = get_device_descriptor(&mut uhci, 1);
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 18);
        let at = uhci.io_mut().now_us();
        assert!((2_000_000..2_010_000).contains(&at), "completed at {at} µs");
    }

    /// A controller that halts under an outstanding transfer fails it at once — an error, not
    /// a timeout, no time spent waiting — and refuses new transfers until it runs again.
    #[test]
    fn a_halted_controller_fails_the_transfer_at_once() {
        let mut sim = Sim::new(0xC000);
        sim.set_naks(u32::MAX);
        let mut uhci = running(&mut sim);
        let mut buffer = [0u8; 8];
        buffer.copy_from_slice(&[0x00, 0x09, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let urb = Urb {
            address: 1,
            endpoint: 0,
            transfer: Transfer::Out(&buffer),
        };
        submit(&mut uhci, &urb).expect("accepted");
        uhci.write(USBCMD, 0);
        let completion = await_completion(&mut uhci, &mut [], CONTROL_TIMEOUT_US, &mut |_| {});
        assert_eq!(completion.status, CompletionStatus::Error);
        assert_eq!(uhci.io_mut().now_us(), 0, "failed on the first poll");
        assert_eq!(submit(&mut uhci, &urb), Err(UrbError::NotRunning));
        uhci.run();
        uhci.io_mut().set_naks(0);
        submit(&mut uhci, &urb).expect("running again: accepted");
        let completion = await_completion(&mut uhci, &mut [], CONTROL_TIMEOUT_US, &mut |_| {});
        assert_eq!(completion.status, CompletionStatus::Completed);
    }

    /// A transfer left outstanding (an orphan) does not wedge the controller: the shared
    /// submit cancels it and the new transfer goes through.
    #[test]
    fn the_shared_submit_cancels_an_orphan() {
        let mut sim = Sim::new(0xC000);
        let mut uhci = running(&mut sim);
        let urb = Urb {
            address: 1,
            endpoint: 0x02,
            transfer: Transfer::Out(&[0x5A; 64]),
        };
        uhci.io_mut().set_naks(u32::MAX);
        submit(&mut uhci, &urb).expect("accepted");
        assert_eq!(HostController::submit(&mut uhci, &urb), Err(UrbError::Busy));
        uhci.io_mut().set_naks(0);
        submit(&mut uhci, &urb).expect("the orphan was cancelled");
        let completion = await_completion(&mut uhci, &mut [], BULK_TIMEOUT_US, &mut |_| {});
        assert_eq!(completion.status, CompletionStatus::Completed);
        assert_eq!(completion.transferred, 64);
    }
}
