//! On target: the poller thread. It wakes every [`POLL_INTERVAL_100NS`] and when a controller's
//! interrupt fires ([`wake`], from the service routine); under an emulator whose UHCI never
//! raises its line, the timer alone drives the poll. Each pass runs one step per controller that
//! has claimed devices ([`poll::step`], under the controller's registry slot lock): the
//! outstanding interrupt-IN poll is harvested, the next device's poll is armed (round-robin,
//! one outstanding per controller), and the arrived report is decoded and its events submitted
//! through the console's key-event seam (keys) or the mouse class service (mouse) after the lock
//! is released.
//!
//! The device table and the per-controller poll state are written only at boot, before the
//! poller thread starts (the single start call site is the end of the USB init, past every
//! controller's probing, and guarded once by [`poll::mark_poller_started`]); from then on the
//! poller is their only reader. The one reader that can run earlier is the controller's service
//! routine, on a claimed device's interrupt line while a later controller's enumeration may
//! still be inside [`claim`] writing a slot — so its [`wake`] checks the `ANY_CLAIMED` flag
//! rather than the table.

use core::sync::atomic::{AtomicBool, Ordering};

use super::super::{registry, MAX_CONTROLLERS};
use super::poll::{self, ControllerState, DeviceTable};
use super::{HidDevice, HidKind, REPORT_BYTES};
use crate::hw::usb::hub::PortPath;
use crate::hw::usb::r#enum::DeviceInfo;
use crate::input::mouclass::{MouseInputData, CONNECT, MOUSE_MOVE_RELATIVE, WHEEL_DELTA};
use crate::interrupt::dpc::{self, Dpc};
use crate::level::{self, At, Dispatch};
use crate::sched::event::{WorkEvent, EVENT_WAKE_INCREMENT};
use crate::sched::wait::{wait_current_for, WaitReason};
use crate::sync::SyncCell;

/// The claimed HID devices. Filled at boot, single-threaded, during the enumeration; the poller
/// thread, started once after all PCI probing, is the only reader afterwards.
static DEVICES: SyncCell<DeviceTable> = SyncCell::new(DeviceTable::new());

/// Whether any HID device is claimed, as a flag rather than a table read: the service routine's
/// [`wake`] runs at the line's level and can fire while a later controller's enumeration is
/// still inside [`claim`] writing a slot, so the interrupt-time check must not touch the table.
static ANY_CLAIMED: AtomicBool = AtomicBool::new(false);

/// The per-controller poll state, one per registry slot, kept across the poller's passes.
static CONTROLLER_STATES: SyncCell<[ControllerState; MAX_CONTROLLERS]> =
    SyncCell::new([ControllerState::new(); MAX_CONTROLLERS]);

/// The poller's wake event: set by the wake DPC (at the dispatch level), waited on (with a
/// timeout) by the poller thread.
static POLL: WorkEvent = WorkEvent::new();

/// The wake DPC: runs at the dispatch level from the queue's drain and sets the poller's event
/// there — the interrupt service runs at the line's level, above the dispatch level, so it
/// only enqueues this.
static WAKE_DPC: Dpc = Dpc::new(wake_dpc, 0);

/// The wake DPC's routine: set the poller's wake event.
fn wake_dpc(dispatch: &mut At<Dispatch>, _: &Dpc, _: usize, _: usize, _: usize) {
    crate::sched::DISPATCHER
        .get(dispatch)
        .set_event(POLL.id(), EVENT_WAKE_INCREMENT);
}

/// The poller thread's wake interval, in 100 ns units: 1 ms, about a frame — a report the
/// device has queued is seen on the next pass.
const POLL_INTERVAL_100NS: i64 = 10_000;

/// The poller thread's priority: the System process's base priority.
const PRIORITY: i8 = 8;

/// Register a claimed HID device in the table. False when the table is full.
pub fn claim(device: HidDevice, path: PortPath, info: &DeviceInfo) -> bool {
    let kind = match device.kind {
        HidKind::Keyboard => "keyboard",
        HidKind::Mouse => "mouse",
        HidKind::Other(_) => "hid",
    };
    let (endpoint, max_packet) = (device.endpoint, device.max_packet);
    // SAFETY: the boot's enumeration is single-threaded and the poller thread starts only after
    // all PCI probing is done; each slot is written once, while empty. The interrupt-time wake
    // path reads only the ANY_CLAIMED flag, never the table.
    let table = unsafe { &mut *DEVICES.get() };
    if table.claim(device).is_none() {
        crate::klog!(
            Debug,
            "usb",
            sos,
            "usb: port {path} address {}: no free HID slot, not claimed",
            info.address
        );
        return false;
    }
    ANY_CLAIMED.store(true, Ordering::Release);
    crate::klog!(
        Debug,
        "usb",
        sos,
        "usb: port {path} address {}: hid {kind} {:#06x}:{:#06x}, endpoint {:#04x}, max packet {}",
        info.address,
        info.vendor,
        info.product,
        endpoint,
        max_packet
    );
    true
}

/// Whether any HID device is claimed. Reads the flag, not the table: the caller can be the
/// controller's service routine, running while a later controller's [`claim`] still writes a
/// slot.
pub fn claimed() -> bool {
    ANY_CLAIMED.load(Ordering::Acquire)
}

/// Start the poller thread — once (the once-guard answers exactly one call), and only when a
/// device was claimed. The single call site is the end of the USB init, after every controller's
/// probing, so the device table's boot-time writes are all complete before the poller reads it:
/// write-once at boot, read-only afterwards.
pub fn start_poller() {
    if !claimed() || !poll::mark_poller_started() {
        return;
    }
    POLL.init();
    crate::sched::idle::start_system_thread(
        crate::sched::database::HID_POLL_THREAD,
        poll_thread,
        PRIORITY,
    );
}

/// Wake the poller, when any device is claimed: called from the controller's service routine
/// (a poll completed and raised the line), which runs at the line's level — above the dispatch
/// level, where raising to set the event would panic — so the service only enqueues the wake
/// DPC here; the DPC sets the event at the dispatch level.
pub fn wake() {
    if !claimed() {
        return;
    }
    dpc::enqueue(&WAKE_DPC, 0, 0);
}

/// The poller thread's routine: wait out the poll interval (or until a controller's interrupt
/// wakes it), then one pass per controller with claimed devices. Never returns.
extern "C" fn poll_thread(_start: u32, _context: u32) -> ! {
    loop {
        wait_current_for(POLL.id(), WaitReason::Executive, Some(POLL_INTERVAL_100NS));
        poll_all();
    }
}

/// One pass of the poller: each controller that has claimed devices gets one step, over its
/// registry slot — the slot's lock is held at the dispatch level while the step runs, so while
/// it is held the one outstanding transfer is the poller's. The report a step brought is handled
/// after the lock is released (the console's seam is entered at the dispatch level).
fn poll_all() {
    // SAFETY: the table and the states are written only at boot, before this thread starts; the
    // poller is their only reader and mutator at runtime.
    let table = unsafe { &mut *DEVICES.get() };
    // SAFETY: same as above: written at boot only, read by this thread alone afterwards.
    let states = unsafe { &mut *CONTROLLER_STATES.get() };
    // The claimed devices' controller indices, first-seen order.
    let mut indices = [0usize; MAX_CONTROLLERS];
    let mut count = 0;
    for device in table.iter() {
        if !indices[..count].contains(&device.controller_index) {
            indices[count] = device.controller_index;
            count += 1;
        }
    }
    for &index in &indices[..count] {
        let mut arrived: Option<(usize, [u8; REPORT_BYTES], usize)> = None;
        registry().with_at(index, |controller| {
            arrived = poll::step(controller, table, index, &mut states[index]);
        });
        if let Some((slot, report, len)) = arrived {
            if let Some(device) = table.get_mut(slot) {
                level::raised::<Dispatch, _>(|dispatch| {
                    handle_report(dispatch, device, &report[..len])
                });
            }
        }
    }
}

/// Decode one arrived report and submit its events: the keyboard's records through the
/// console's key-event seam, the mouse's record to the mouse class service.
fn handle_report(dispatch: &mut At<Dispatch>, device: &mut HidDevice, report: &[u8]) {
    match device.kind {
        HidKind::Keyboard => {
            device.keyboard.report(report, &mut |record| {
                crate::csr::key_event(dispatch, record)
            });
        }
        HidKind::Mouse => {
            if let Some(event) = device.mouse.report(report) {
                let record = MouseInputData {
                    unit_id: 0,
                    flags: MOUSE_MOVE_RELATIVE,
                    button_flags: event.button_flags,
                    button_data: (event.wheel as i16).wrapping_mul(WHEEL_DELTA) as u16,
                    raw_buttons: u32::from(event.buttons),
                    last_x: i32::from(event.dx),
                    last_y: i32::from(event.dy),
                    extra_information: 0,
                };
                (CONNECT.class_service)(dispatch, &[record]);
            }
        }
        HidKind::Other(_) => {}
    }
}
