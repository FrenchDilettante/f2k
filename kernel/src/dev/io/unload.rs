//! The unload's states: NtUnloadDriver's check, the deferred unload a last close runs, and the
//! opens a device's state refuses.

use crate::dev::ntddk::{
    DOE_DELETE_PENDING,
    DOE_UNLOAD_PENDING,
    DO_DEVICE_INITIALIZING,
    DO_EXCLUSIVE,
    DRVO_UNLOAD_INVOKED,
};
use crate::status::*;

/// A device as an unload weighs it: its ReferenceCount (the opens holding it), whether a device is
/// attached above it, and its DEVOBJ_EXTENSION's ExtensionFlags.
pub struct UnloadWeight<'a> {
    pub references: i32,
    pub attached: bool,
    pub extension_flags: &'a mut u32,
}

/// NtUnloadDriver's check (IopCheckUnloadDriver): STATUS_INVALID_DEVICE_REQUEST for a driver with
/// no unload routine or whose unload ran; else every device marked DOE_UNLOAD_PENDING (refusing
/// opens, [`open_refusal`]), and whether the unload runs now (no device referenced or attached to;
/// the driver then marked DRVO_UNLOAD_INVOKED). Otherwise the last reference runs it
/// ([`unload_due`]); NtUnloadDriver succeeds either way.
pub fn check_unload<'a>(
    driver_flags: &mut u32,
    has_unload: bool,
    devices: impl IntoIterator<Item = UnloadWeight<'a>>,
) -> Result<bool, NtStatus> {
    if !has_unload || *driver_flags & DRVO_UNLOAD_INVOKED != 0 {
        return Err(STATUS_INVALID_DEVICE_REQUEST);
    }
    let mut now = true;
    for device in devices {
        *device.extension_flags |= DOE_UNLOAD_PENDING;
        if device.references != 0 || device.attached {
            now = false;
        }
    }
    if now {
        *driver_flags |= DRVO_UNLOAD_INVOKED;
    }
    Ok(now)
}

/// Whether a device's last reference gone runs its driver's pending unload
/// (IopCompleteUnloadOrDelete): every device unreferenced, unattached and DOE_UNLOAD_PENDING, the
/// unload not run yet; the driver then marked DRVO_UNLOAD_INVOKED, so that it runs once.
pub fn unload_due<'a>(
    driver_flags: &mut u32,
    devices: impl IntoIterator<Item = UnloadWeight<'a>>,
) -> bool {
    if *driver_flags & DRVO_UNLOAD_INVOKED != 0 {
        return false;
    }
    let due = devices.into_iter().all(|device| {
        device.references == 0
            && !device.attached
            && *device.extension_flags & DOE_UNLOAD_PENDING != 0
    });
    if due {
        *driver_flags |= DRVO_UNLOAD_INVOKED;
    }
    due
}

/// An open's refusal by the device's state (Windows 2000's IopParseDevice): a device still
/// initializing, or whose driver's unload or whose own delete is pending, is
/// STATUS_NO_SUCH_DEVICE (ERROR_FILE_NOT_FOUND, as the `drvload` capture's `unloadopen` block
/// shows); an exclusive device already open STATUS_ACCESS_DENIED.
pub fn open_refusal(device_flags: u32, references: i32, extension_flags: u32) -> Option<NtStatus> {
    if device_flags & DO_DEVICE_INITIALIZING != 0
        || extension_flags & (DOE_UNLOAD_PENDING | DOE_DELETE_PENDING) != 0
    {
        return Some(STATUS_NO_SUCH_DEVICE);
    }
    if device_flags & DO_EXCLUSIVE != 0 && references > 0 {
        return Some(STATUS_ACCESS_DENIED);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device as the unload tests weigh it: its references, and its extension flags.
    struct Device {
        references: i32,
        attached: bool,
        flags: u32,
    }

    impl Device {
        fn open(references: i32) -> Device {
            Device {
                references,
                attached: false,
                flags: 0,
            }
        }
    }

    fn weights(devices: &mut [Device]) -> impl Iterator<Item = UnloadWeight<'_>> {
        devices.iter_mut().map(|device| UnloadWeight {
            references: device.references,
            attached: device.attached,
            extension_flags: &mut device.flags,
        })
    }

    /// The `unload` capture: with no device open, NtUnloadDriver unloads at once, the driver
    /// marked DRVO_UNLOAD_INVOKED; a driver without DriverUnload, or whose unload ran, refuses.
    #[test]
    fn an_unload_with_nothing_open_runs_at_once() {
        let mut driver = crate::dev::ntddk::DRVO_LEGACY_DRIVER;
        let mut devices = [Device::open(0), Device::open(0)];
        assert_eq!(
            check_unload(&mut driver, true, weights(&mut devices)),
            Ok(true)
        );
        assert_ne!(driver & DRVO_UNLOAD_INVOKED, 0);
        assert!(devices.iter().all(|d| d.flags & DOE_UNLOAD_PENDING != 0));
        assert_eq!(
            check_unload(&mut driver, true, weights(&mut devices)),
            Err(STATUS_INVALID_DEVICE_REQUEST)
        );
        assert!(!unload_due(&mut driver, weights(&mut devices)));
        let mut driver = 0;
        assert_eq!(
            check_unload(&mut driver, false, weights(&mut [Device::open(0)])),
            Err(STATUS_INVALID_DEVICE_REQUEST)
        );
        // A driver with no device left unloads at once too.
        assert_eq!(check_unload(&mut driver, true, weights(&mut [])), Ok(true));
    }

    /// The `unloadopen` capture: with a handle open the unload is left pending (NtUnloadDriver
    /// succeeds all the same), a new open of the device is refused, a second unload request
    /// leaves it pending, and the last close runs it, once.
    #[test]
    fn an_unload_with_a_handle_open_waits_for_its_last_close() {
        let mut driver = 0;
        // Two handles open on the first device.
        let mut devices = [Device::open(2), Device::open(0)];
        assert_eq!(
            check_unload(&mut driver, true, weights(&mut devices)),
            Ok(false)
        );
        assert_eq!(driver & DRVO_UNLOAD_INVOKED, 0);
        assert_eq!(
            open_refusal(0, devices[0].references, devices[0].flags),
            Some(STATUS_NO_SUCH_DEVICE)
        );
        assert_eq!(
            open_refusal(0, devices[1].references, devices[1].flags),
            Some(STATUS_NO_SUCH_DEVICE)
        );
        assert_eq!(
            check_unload(&mut driver, true, weights(&mut devices)),
            Ok(false)
        );
        // The first close: the second handle still holds the device.
        devices[0].references -= 1;
        assert!(!unload_due(&mut driver, weights(&mut devices)));
        devices[0].references -= 1;
        assert!(unload_due(&mut driver, weights(&mut devices)));
        assert_ne!(driver & DRVO_UNLOAD_INVOKED, 0);
        assert!(!unload_due(&mut driver, weights(&mut devices)));
    }

    /// A device attached to holds the unload as an open does; a device the unload never marked
    /// (made after it) keeps the driver loaded.
    #[test]
    fn an_attached_or_unmarked_device_holds_the_unload() {
        let mut driver = 0;
        let mut devices = [Device {
            references: 0,
            attached: true,
            flags: 0,
        }];
        assert_eq!(
            check_unload(&mut driver, true, weights(&mut devices)),
            Ok(false)
        );
        devices[0].attached = false;
        assert!(unload_due(&mut driver, weights(&mut devices)));
        let mut driver = 0;
        assert!(!unload_due(&mut driver, weights(&mut [Device::open(0)])));
    }

    /// The opens a device refuses: initializing, its driver's unload or its own delete pending
    /// (STATUS_NO_SUCH_DEVICE), exclusive and open (STATUS_ACCESS_DENIED).
    #[test]
    fn opens_are_refused_by_the_device_s_state() {
        use crate::dev::ntddk::DO_DEVICE_HAS_NAME;
        assert_eq!(open_refusal(DO_DEVICE_HAS_NAME, 0, 0), None);
        assert_eq!(open_refusal(DO_DEVICE_HAS_NAME, 3, 0), None);
        assert_eq!(
            open_refusal(DO_DEVICE_INITIALIZING, 0, 0),
            Some(STATUS_NO_SUCH_DEVICE)
        );
        assert_eq!(
            open_refusal(0, 0, DOE_DELETE_PENDING),
            Some(STATUS_NO_SUCH_DEVICE)
        );
        assert_eq!(
            open_refusal(DO_EXCLUSIVE, 1, DOE_UNLOAD_PENDING),
            Some(STATUS_NO_SUCH_DEVICE)
        );
        assert_eq!(open_refusal(DO_EXCLUSIVE, 1, 0), Some(STATUS_ACCESS_DENIED));
        assert_eq!(open_refusal(DO_EXCLUSIVE, 0, 0), None);
    }

    /// A device deleted while open stays on its driver's list, so its reference holds the
    /// driver's unload as an open device's does; its last close frees it, and the unload is due.
    #[test]
    fn a_device_deleted_while_open_holds_the_unload() {
        let mut driver = 0;
        let mut devices = [
            Device {
                references: 1,
                attached: false,
                flags: DOE_DELETE_PENDING,
            },
            Device::open(0),
        ];
        assert_eq!(
            check_unload(&mut driver, true, weights(&mut devices)),
            Ok(false)
        );
        // The last close frees the deleted device: off the list, the rest weighed.
        assert!(unload_due(&mut driver, weights(&mut devices[1..])));
    }
}
