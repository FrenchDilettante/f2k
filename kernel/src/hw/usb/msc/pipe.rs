//! The pipe layer under the bulk-only transport: the [`BulkPipe`] seam a LUN runs its commands
//! over (the host tests fake it with a scripted device, `super::fake`), and its adapters over a
//! [`HostController`] — [`DirectPipe`] straight over a controller at hand (the discovery-time
//! probe), [`RegistryPipe`] over a bound controller's registry slot (the LUN's transfers once the
//! boot's enumeration is done).
//!
//! Each bulk transfer runs through the seam's shared wait ([`wait`]): submitted, polled, and
//! cancelled after [`wait::BULK_TIMEOUT_US`] without a completion, so a device that stops
//! answering fails its transfer ([`PipeError::TimedOut`]) and leaves the controller usable for
//! the next one. A stall reaches the pipe's caller as [`PipeError::Stalled`], kept apart from
//! the other failures, for the transport's error recovery. The recovery's own requests — the
//! class-specific Bulk-Only Mass Storage Reset and CLEAR_FEATURE(ENDPOINT_HALT), both no-data
//! control requests to endpoint 0 — go through [`BulkPipe::control`], and the host side's data
//! toggle is returned to DATA0 through [`BulkPipe::reset_toggle`].

use crate::hw::usb::r#enum::{control_transfer, setup_packet};
use crate::hw::usb::uhci::DATA_BYTES;
use crate::hw::usb::{
    wait,
    Completion,
    CompletionStatus,
    HostController,
    Registry,
    Transfer,
    Urb,
    UrbError,
};
use crate::status::{NtStatus, STATUS_IO_DEVICE_ERROR, STATUS_IO_TIMEOUT, STATUS_NO_SUCH_DEVICE};

// --- The bulk pipe seam --------------------------------------------------------------------------

/// Why a bulk transfer could not run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PipeError {
    /// The device stalled the endpoint.
    Stalled,
    /// The transfer failed on the bus (CRC/timeout after the retries, babble), the controller
    /// failed under it, or the controller could never run it.
    Error,
    /// The transfer did not complete within [`wait::BULK_TIMEOUT_US`] and was cancelled.
    TimedOut,
    /// The pipe has no controller to run it on, or the controller is not running.
    Unavailable,
}

impl PipeError {
    /// The NT status a failed transfer surfaces as.
    pub const fn status(self) -> NtStatus {
        match self {
            PipeError::Stalled | PipeError::Error => STATUS_IO_DEVICE_ERROR,
            PipeError::TimedOut => STATUS_IO_TIMEOUT,
            PipeError::Unavailable => STATUS_NO_SUCH_DEVICE,
        }
    }
}

/// A control request with no data stage, to the device's endpoint 0: the SETUP packet's fields
/// (wLength is 0).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ControlRequest {
    /// bmRequestType.
    pub bm_request_type: u8,
    /// bRequest.
    pub b_request: u8,
    /// wValue.
    pub w_value: u16,
    /// wIndex.
    pub w_index: u16,
}

impl ControlRequest {
    /// The class-specific Bulk-Only Mass Storage Reset (BOT 1.0 §3.1): class, interface
    /// recipient, host to device (0x21), bRequest 0xFF, wIndex the interface number.
    pub const fn bulk_only_reset(interface: u8) -> Self {
        ControlRequest {
            bm_request_type: 0x21,
            b_request: 0xFF,
            w_value: 0,
            w_index: interface as u16,
        }
    }

    /// CLEAR_FEATURE(ENDPOINT_HALT) to endpoint `ep` (USB 2.0 §9.4.1): standard, endpoint
    /// recipient (0x02), bRequest 1, feature selector 0, wIndex the endpoint address. The device
    /// clears the halt and returns the endpoint's data toggle to DATA0 (§9.4.5).
    pub const fn clear_halt(ep: u8) -> Self {
        ControlRequest {
            bm_request_type: 0x02,
            b_request: 0x01,
            w_value: 0,
            w_index: ep as u16,
        }
    }
}

/// The pipe a LUN runs its BOT transactions over: the bulk-OUT endpoint sends the CBW (and a
/// WRITE's data), the bulk-IN one receives the data stage and the CSW; endpoint 0 carries the
/// transport's recovery requests. The host tests fake the pipe with a scripted device behind
/// it; [`RegistryPipe`] drives a bound controller's endpoints.
pub trait BulkPipe {
    /// The largest single bulk transfer the pipe moves (its staging buffer's size). Data
    /// stages are chunked to this.
    fn max_transfer(&self) -> usize;

    /// Send `data` on the bulk-OUT endpoint `ep`. Err when the transfer failed.
    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError>;

    /// Receive into `buffer` on the bulk-IN endpoint `ep`, returning how many bytes moved.
    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError>;

    /// Run a no-data control request to the device's endpoint 0 (within
    /// [`wait::CONTROL_TIMEOUT_US`]). Err when it stalled, failed or never completed.
    fn control(&mut self, request: ControlRequest) -> Result<(), PipeError>;

    /// Return the host side's data toggle for endpoint `ep` (bit 7 set for IN) to DATA0
    /// ([`HostController::reset_toggle`]).
    fn reset_toggle(&mut self, ep: u8);

    /// Wait at least `microseconds` on the controller's clock ([`HostController::delay_us`]): a
    /// busy wait.
    fn delay_us(&mut self, microseconds: u32);
}

impl<P: BulkPipe + ?Sized> BulkPipe for &mut P {
    fn max_transfer(&self) -> usize {
        (**self).max_transfer()
    }

    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError> {
        (**self).bulk_out(ep, data)
    }

    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError> {
        (**self).bulk_in(ep, buffer)
    }

    fn control(&mut self, request: ControlRequest) -> Result<(), PipeError> {
        (**self).control(request)
    }

    fn reset_toggle(&mut self, ep: u8) {
        (**self).reset_toggle(ep);
    }

    fn delay_us(&mut self, microseconds: u32) {
        (**self).delay_us(microseconds);
    }
}

// --- The bulk transfer over a host controller (the pipes' engine) -------------------------------

/// Run one bulk-OUT transfer over a [`HostController`]: submit the URB on `endpoint` and wait
/// for its completion ([`wait::await_completion`], running `pump` between polls, for at most
/// [`wait::BULK_TIMEOUT_US`]). Err when the submission was refused, the completion never came
/// (the transfer cancelled), or the device stalled/failed.
pub(crate) fn bulk_out<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    endpoint: u8,
    data: &[u8],
    pump: &mut dyn FnMut(&mut HC),
) -> Result<Completion, PipeError> {
    let urb = Urb {
        address,
        endpoint,
        transfer: Transfer::Out(data),
    };
    wait::submit(controller, &urb).map_err(refused)?;
    outcome(wait::await_completion(
        controller,
        &mut [],
        wait::BULK_TIMEOUT_US,
        pump,
    ))
}

/// Run one bulk-IN transfer over a [`HostController`]: as [`bulk_out`], the data copied back
/// into `buffer`.
pub(crate) fn bulk_in<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    endpoint: u8,
    buffer: &mut [u8],
    pump: &mut dyn FnMut(&mut HC),
) -> Result<Completion, PipeError> {
    let urb = Urb {
        address,
        endpoint,
        transfer: Transfer::In(&mut *buffer),
    };
    wait::submit(controller, &urb).map_err(refused)?;
    outcome(wait::await_completion(
        controller,
        buffer,
        wait::BULK_TIMEOUT_US,
        pump,
    ))
}

/// Run one no-data control request over a [`HostController`]: the SETUP packet alone, through
/// the enumeration's control seam ([`control_transfer`], bounded by
/// [`wait::CONTROL_TIMEOUT_US`]). A refused submission or a timed-out transfer (the seam reports
/// both as no completion) is [`PipeError::Error`]; a stall is [`PipeError::Stalled`].
pub(crate) fn control<HC: HostController + ?Sized>(
    controller: &mut HC,
    address: u8,
    request: ControlRequest,
    pump: &mut dyn FnMut(&mut HC),
) -> Result<(), PipeError> {
    let mut setup = setup_packet(
        request.bm_request_type,
        request.b_request,
        request.w_value,
        request.w_index,
        0,
    );
    let completion = control_transfer(
        controller,
        address,
        &mut setup,
        false,
        "msc control request",
        &mut |_| {},
        pump,
    )
    .ok_or(PipeError::Error)?;
    outcome(completion).map(|_| ())
}

/// A refused submission as the pipe reports it: a controller that runs nothing (or a port that
/// is off) is unavailable; anything else the transfer could never run as asked.
const fn refused(error: UrbError) -> PipeError {
    match error {
        UrbError::NotRunning | UrbError::NotEnabled => PipeError::Unavailable,
        UrbError::Busy | UrbError::TooLarge | UrbError::Invalid => PipeError::Error,
    }
}

/// A finished transfer as the pipe reports it, a stall and a timeout each kept apart.
const fn outcome(completion: Completion) -> Result<Completion, PipeError> {
    match completion.status {
        CompletionStatus::Completed => Ok(completion),
        CompletionStatus::Stalled => Err(PipeError::Stalled),
        CompletionStatus::TimedOut => Err(PipeError::TimedOut),
        CompletionStatus::Error | CompletionStatus::Cancelled => Err(PipeError::Error),
    }
}

/// A bulk pipe straight over one host controller (the discovery-time pipe: the controller is at
/// hand, not yet — or already — in the registry).
pub struct DirectPipe<'a, HC: HostController + ?Sized> {
    /// The controller the transfers run on.
    pub controller: &'a mut HC,
    /// The device's address.
    pub address: u8,
}

impl<HC: HostController + ?Sized> BulkPipe for DirectPipe<'_, HC> {
    fn max_transfer(&self) -> usize {
        DATA_BYTES
    }

    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError> {
        bulk_out(self.controller, self.address, ep, data, &mut |_| {})
            .map(|completion| completion.transferred)
    }

    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError> {
        bulk_in(self.controller, self.address, ep, buffer, &mut |_| {})
            .map(|completion| completion.transferred)
    }

    fn control(&mut self, request: ControlRequest) -> Result<(), PipeError> {
        control(self.controller, self.address, request, &mut |_| {})
    }

    fn reset_toggle(&mut self, ep: u8) {
        self.controller.reset_toggle(self.address, ep);
    }

    fn delay_us(&mut self, microseconds: u32) {
        self.controller.delay_us(microseconds);
    }
}

/// The bulk pipe over the controller bound at `index` in a USB registry: the LUN's transactions
/// run on that controller after the boot's enumeration is done, each transfer holding the
/// registry slot's lock for its whole run (at most [`wait::BULK_TIMEOUT_US`] and the cancel).
pub struct RegistryPipe {
    registry: &'static Registry,
    index: usize,
    address: u8,
}

impl RegistryPipe {
    /// The pipe to the device at `address` behind the controller bound at `index`.
    pub const fn new(registry: &'static Registry, index: usize, address: u8) -> Self {
        RegistryPipe {
            registry,
            index,
            address,
        }
    }
}

impl BulkPipe for RegistryPipe {
    fn max_transfer(&self) -> usize {
        // The schedule's packet staging buffer: a bulk transfer stages its whole data there.
        DATA_BYTES
    }

    fn bulk_out(&mut self, ep: u8, data: &[u8]) -> Result<u32, PipeError> {
        let mut result = Err(PipeError::Unavailable);
        self.registry.with_at(self.index, |controller| {
            result = bulk_out(controller, self.address, ep, data, &mut |_| {});
        });
        result.map(|completion| completion.transferred)
    }

    fn bulk_in(&mut self, ep: u8, buffer: &mut [u8]) -> Result<u32, PipeError> {
        let mut result = Err(PipeError::Unavailable);
        self.registry.with_at(self.index, |controller| {
            result = bulk_in(controller, self.address, ep, buffer, &mut |_| {});
        });
        result.map(|completion| completion.transferred)
    }

    fn control(&mut self, request: ControlRequest) -> Result<(), PipeError> {
        let mut result = Err(PipeError::Unavailable);
        self.registry.with_at(self.index, |controller| {
            result = control(controller, self.address, request, &mut |_| {});
        });
        result
    }

    fn reset_toggle(&mut self, ep: u8) {
        self.registry.with_at(self.index, |controller| {
            controller.reset_toggle(self.address, ep)
        });
    }

    fn delay_us(&mut self, microseconds: u32) {
        // The controller's clock is reached through its slot, so the slot's lock is held for the
        // delay. Only the probe's TEST UNIT READY retries wait, and the probe runs over a
        // [`DirectPipe`]; a registry-served LUN's reads and writes never delay.
        self.registry
            .with_at(self.index, |controller| controller.delay_us(microseconds));
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;

    use super::*;
    use crate::hw::usb::uhci::sim::{Fault, Sim};
    use crate::hw::usb::wait::tests::running;
    use crate::status::STATUS_INVALID_PARAMETER;

    /// The pipe error maps to its NT status.
    #[test]
    fn the_pipe_errors_map_to_statuses() {
        assert_eq!(PipeError::Stalled.status(), STATUS_IO_DEVICE_ERROR);
        assert_eq!(PipeError::Error.status(), STATUS_IO_DEVICE_ERROR);
        assert_eq!(PipeError::TimedOut.status(), STATUS_IO_TIMEOUT);
        assert_eq!(PipeError::Unavailable.status(), STATUS_NO_SUCH_DEVICE);
        assert_ne!(STATUS_IO_TIMEOUT, STATUS_IO_DEVICE_ERROR);
        assert_ne!(STATUS_INVALID_PARAMETER, STATUS_IO_DEVICE_ERROR);
    }

    /// Over a controller at hand: a stalled endpoint reaches the caller as a stall; a device
    /// that NAKs forever times the transfer out after the bulk bound of simulated time, and the
    /// next transfer on the same pipe goes through.
    #[test]
    fn the_direct_pipe_reports_a_stall_and_a_timeout_apart() {
        let mut sim = Sim::new(0xC000);
        let mut uhci = running(&mut sim);
        let mut pipe = DirectPipe {
            controller: &mut uhci,
            address: 1,
        };
        pipe.controller.io_mut().set_fault(Some(Fault::Stall));
        assert_eq!(pipe.bulk_out(0x02, &[0x11; 31]), Err(PipeError::Stalled));

        pipe.controller.io_mut().set_naks(u32::MAX);
        let start = pipe.controller.io_mut().now_us();
        let mut csw = [0u8; 13];
        assert_eq!(pipe.bulk_in(0x81, &mut csw), Err(PipeError::TimedOut));
        let waited = pipe.controller.io_mut().now_us() - start;
        assert!(
            (u64::from(wait::BULK_TIMEOUT_US)..u64::from(wait::BULK_TIMEOUT_US) + 3_000)
                .contains(&waited),
            "timed out after {waited} µs"
        );

        pipe.controller.io_mut().set_naks(0);
        pipe.controller.io_mut().queue_response(&[0x55; 13]);
        assert_eq!(pipe.bulk_in(0x81, &mut csw), Ok(13));
        assert_eq!(csw, [0x55; 13]);
    }

    /// Over a bound controller's registry slot: the stall is no longer collapsed into a
    /// generic error, and an unbound slot is unavailable.
    #[test]
    fn the_registry_pipe_passes_a_stall_through() {
        let registry: &'static Registry = Box::leak(Box::new(Registry::new()));
        let sim: &'static mut Sim = Box::leak(Box::new(Sim::new(0xC000)));
        sim.set_fault(Some(Fault::Stall));
        let uhci: &'static mut dyn HostController = Box::leak(Box::new(running(sim)));
        assert!(registry.register(uhci));
        let mut pipe = RegistryPipe::new(registry, 0, 1);
        assert_eq!(pipe.bulk_out(0x02, &[0x11; 31]), Err(PipeError::Stalled));
        assert_eq!(pipe.bulk_out(0x02, &[0x11; 31]), Ok(31));
        let mut unbound = RegistryPipe::new(registry, 1, 1);
        assert_eq!(
            unbound.bulk_out(0x02, &[0x11; 31]),
            Err(PipeError::Unavailable)
        );
    }

    /// The recovery's control requests go out over endpoint 0 as SETUP-only transfers with the
    /// spec's bytes: the class reset (0x21, 0xFF, wIndex the interface) and
    /// CLEAR_FEATURE(ENDPOINT_HALT) (0x02, 0x01, wIndex the endpoint); a stalled request is a
    /// stall to the caller.
    #[test]
    fn the_control_requests_go_out_byte_exact() {
        let mut sim = Sim::new(0xC000);
        let mut uhci = running(&mut sim);
        let mut pipe = DirectPipe {
            controller: &mut uhci,
            address: 1,
        };
        assert_eq!(pipe.control(ControlRequest::bulk_only_reset(2)), Ok(()));
        assert_eq!(
            pipe.controller.io_mut().staged(0, 8),
            [0x21, 0xFF, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00]
        );
        assert_eq!(pipe.control(ControlRequest::clear_halt(0x81)), Ok(()));
        assert_eq!(
            pipe.controller.io_mut().staged(0, 8),
            [0x02, 0x01, 0x00, 0x00, 0x81, 0x00, 0x00, 0x00]
        );
        pipe.controller.io_mut().set_fault(Some(Fault::Stall));
        assert_eq!(
            pipe.control(ControlRequest::clear_halt(0x02)),
            Err(PipeError::Stalled)
        );
    }
}
