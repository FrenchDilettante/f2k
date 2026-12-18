//! NtLoadDriver and NtUnloadDriver: the service key read, the driver's image mapped and its
//! DRIVER_OBJECT made, DriverEntry and DriverUnload run; and RtlWriteRegistryValue.

use core::mem::size_of;

use rtl::cstr::ascii_into;

use super::*;
use crate::cm::{with_registry, Key};
use crate::dev::loader::{self, LoadError, MappedImage};
use crate::dev::ntddk::*;
use crate::status::*;

/// `\Registry\`, which a service key's name starts with.
const REGISTRY: &str = "\\Registry\\";

/// The longest registry path a load reads, in units.
const MAX_PATH: usize = 260;

/// The service key the caller names (`\Registry\Machine\System\CurrentControlSet\Services\X`):
/// the key, and its own name (the driver's). STATUS_OBJECT_NAME_NOT_FOUND when it does not
/// exist.
fn service_key(units: &[u16]) -> Result<(Key, ObName), NtStatus> {
    if !starts_with(units, REGISTRY) {
        return Err(STATUS_OBJECT_NAME_NOT_FOUND);
    }
    let below = &units[REGISTRY.len()..];
    let mut path = [0u16; MAX_PATH];
    let length = registry_path_below_root(below, &mut path).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    let key = with_registry(|registry| registry.open(registry.root(), &path[..length]))?;
    let (_, own) = split(units);
    let own = ObName::of(own).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    Ok((key, own))
}

/// The registry's own spelling of each component of `below` (a path below `\Registry`), into
/// `out` as the object manager names the key: its length.
fn registry_path(below: &[u16], out: &mut [u16]) -> Option<usize> {
    /// The longest key name the registry's spelling is read for, in units (a key name's
    /// limit on Windows 2000 is 255).
    const UNITS: usize = 256;
    let mut path = [0u16; MAX_PATH];
    let length = registry_path_below_root(below, &mut path)?;
    let path = &path[..length];
    let mut written = 0;
    let mut root = [0u16; 8];
    let n = ascii_into(&mut root, b"REGISTRY");
    push_object_component(0, &root[..n], out, &mut written)?;
    let mut so_far = 0;
    for (index, component) in path.split(|&unit| unit == SEPARATOR).enumerate() {
        so_far += component.len() + usize::from(index > 0);
        let mut spelled = [0u16; UNITS];
        let n = with_registry(|registry| {
            let key = registry.open(registry.root(), &path[..so_far]).ok()?;
            let name = registry.info(key).ok()?.name.as_chunks::<2>().0;
            for (slot, pair) in spelled.get_mut(..name.len())?.iter_mut().zip(name) {
                *slot = u16::from_le_bytes(*pair);
            }
            Some(name.len())
        })?;
        push_object_component(index + 1, &spelled[..n], out, &mut written)?;
    }
    Some(written)
}

/// A value of `key` as units (REG_SZ or REG_EXPAND_SZ, its NUL dropped), into `out`: its
/// length; none when the key has no such string.
fn string_value(key: Key, name: &str, out: &mut [u16]) -> Option<usize> {
    let mut units = [0u16; 32];
    let n = ascii_into(&mut units, name.as_bytes());
    with_registry(|registry| {
        let value = registry.query_value(key, &units[..n]).ok()?;
        if !matches!(value.kind, 1 | 2) {
            return None;
        }
        let mut length = 0;
        for pair in value.data.as_chunks::<2>().0 {
            let unit = u16::from_le_bytes([pair[0], pair[1]]);
            if unit == 0 {
                break;
            }
            *out.get_mut(length)? = unit;
            length += 1;
        }
        Some(length)
    })
}

/// `name` as the namespace walks it.
fn driver_path(name: &ObName) -> crate::nt::attributes::Name {
    let mut path = crate::nt::attributes::Name::new();
    path.try_extend_from_slice(name.units())
        .expect("a driver's name fits a path");
    path
}

/// The loaded driver the namespace names `name` (`\Driver\<service>`): its slot.
fn driver_named(name: &ObName) -> Option<u16> {
    let object = crate::ob::locked(|directory| directory.driver_at(&mut driver_path(name)))?;
    with_io(|io| {
        io.drivers
            .iter()
            .position(|slot| slot.is_some_and(|driver| driver.object == object))
            .map(|slot| slot as u16)
    })
}

/// The image's status as NtLoadDriver reports it.
fn load_status(error: LoadError) -> NtStatus {
    match error {
        LoadError::NotAnImage(_) | LoadError::Malformed | LoadError::NoRelocations => {
            STATUS_INVALID_IMAGE_FORMAT
        }
        LoadError::UnsupportedRelocation(_) => STATUS_INVALID_IMAGE_FORMAT,
        LoadError::Unresolved => STATUS_DRIVER_ENTRYPOINT_NOT_FOUND,
        LoadError::OutOfRegion | LoadError::OutOfFrames => STATUS_INSUFFICIENT_RESOURCES,
    }
}

/// NtLoadDriver's work, for the service key `units` names (see [`super`]'s notes).
pub fn load_driver(units: &[u16]) -> Result<(), NtStatus> {
    serialized(|| on_driver_stack(|| load(units)))
}

/// The `\Driver\<name>` name.
fn driver_name(own: &ObName) -> Option<ObName> {
    let mut prefix = [0u16; 8];
    let n = ascii_into(&mut prefix, b"\\Driver\\");
    ObName::joined(&[&prefix[..n], own.units()])
}

fn load(units: &[u16]) -> Result<(), NtStatus> {
    let (key, own) = service_key(units)?;
    let name = driver_name(&own).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    if driver_named(&name).is_some() {
        return Err(STATUS_IMAGE_ALREADY_LOADED);
    }
    let mut image_path = [0u16; MAX_PATH];
    let Some(length) = string_value(key, "ImagePath", &mut image_path) else {
        crate::dbgprint::unhandled(
            "ntoskrnl",
            "NtLoadDriver",
            format_args!("DriverServiceName={}", Units(units)),
            format_args!("a service key without an ImagePath is not yet implemented"),
        );
        return Err(STATUS_OBJECT_NAME_NOT_FOUND);
    };
    let image_path = &image_path[..length];
    // The RegistryPath before the image is mapped: its refusal leaves nothing mapped.
    let mut registry = [0u16; MAX_PATH];
    let registry_length =
        registry_path(&units[REGISTRY.len()..], &mut registry).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    let file = crate::nt::file::read_whole_file(image_path)?;
    let image = loader::map_driver_image(file.as_ref()).map_err(load_status)?;
    drop(file);
    enter_image(
        image,
        name,
        &own,
        image_path,
        &registry[..registry_length],
        &mut |_| {},
    )
    .map(|_| ())
}

/// The boot's load of a driver image from its bytes — the `fastfat.sys` boot module's frames, or
/// the volume's `/fastfat.sys` when the loader carried no module: the image mapped, DriverEntry
/// called with a null registry path (the recorded seam) and the driver registered under
/// `\Driver\<name>`. It runs single-threaded in the boot, under the load lock on a drivers'
/// stack as NtLoadDriver's load does, and the driver is never unloaded (a recorded seam). Each
/// step goes to `report` (the boot wiring's COM1 report). The driver object's address on
/// success.
pub fn load_boot_driver(
    file: &[u8],
    name: &str,
    report: &mut dyn FnMut(core::fmt::Arguments<'_>),
) -> Result<u32, NtStatus> {
    serialized(|| on_driver_stack(|| load_boot(file, name, report)))
}

fn load_boot(
    file: &[u8],
    name: &str,
    report: &mut dyn FnMut(core::fmt::Arguments<'_>),
) -> Result<u32, NtStatus> {
    let mut wide = [0u16; 64];
    let length = ascii_into(&mut wide, name.as_bytes());
    let own = ObName::of(&wide[..length]).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    let name = driver_name(&own).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    if driver_named(&name).is_some() {
        return Err(STATUS_IMAGE_ALREADY_LOADED);
    }
    let image = loader::map_driver_image(file).map_err(load_status)?;
    report(format_args!(
        "image mapped at {:#x} ({} bytes), {} imports resolved",
        image.base, image.size, image.imports
    ));
    // The boot's load carries no service key and no image path: the registry path DriverEntry
    // is handed is null (the recorded seam).
    enter_image(image, name, &own, &[], &[], report)
}

/// The boot partition's disk device, created through the same `IoCreateDevice` body a loaded
/// driver's device goes through ([`crate::dev::exports`]), owned by the boot's own driver
/// object — the mount's target (the recorded seam: the boot creates the target itself, no
/// storage class driver yet). The device object's address on success.
pub fn boot_disk_device(name: &str) -> Result<u32, NtStatus> {
    let mut wide = [0u16; 64];
    let length = ascii_into(&mut wide, name.as_bytes());
    let own = ObName::of(&wide[..length]).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    let driver = make_boot_object(&own).ok_or(STATUS_INSUFFICIENT_RESOURCES)?;
    let mut device = 0u32;
    let status = crate::dev::exports::target::f2k_export_IoCreateDevice(
        driver,
        0,
        0,
        FILE_DEVICE_DISK,
        0,
        0,
        &raw mut device,
    );
    let status = NtStatus(status as u32);
    if nt_error(status) {
        // SAFETY: the boot's object, just made and owning no device (the create refused).
        unsafe { release(driver) };
        return Err(status);
    }
    // IopReadyDeviceObjects for the boot's own object: the device is ready once made — the boot
    // clears DO_DEVICE_INITIALIZING itself, as enter_image's ready step does for a driver's
    // devices once DriverEntry returns (the boot's object has no DriverEntry to return from).
    // An open on a device still initializing is refused (dev::io::unload), so the mount target
    // must not carry the flag.
    with_io(|_| {
        // SAFETY: the device just made (see `at`).
        unsafe { at::<DeviceObject>(device) }.flags &= !DO_DEVICE_INITIALIZING;
    });
    Ok(device)
}

/// The boot's own driver object: a DRIVER_OBJECT in the I/O manager's arena, every
/// MajorFunction entry the I/O manager's refusal, named `\Driver\<name>` — the owner of the
/// boot partition's disk device. It owns no image and is never unloaded.
fn make_boot_object(name: &ObName) -> Option<u32> {
    let room = name.units().len() * 2 + 2;
    let block = allocate(size_of::<DriverObject>() + room)?;
    // SAFETY: the block just made (see `at`): the DRIVER_OBJECT at its start.
    let driver = unsafe { at::<DriverObject>(block) };
    driver.kind = IO_TYPE_DRIVER;
    driver.size = size_of::<DriverObject>() as u16;
    driver.flags = DRVO_LEGACY_DRIVER;
    driver.major_function = [invalid_device_request as *const () as u32; MAJOR_FUNCTIONS];
    let names = core::mem::offset_of!(DriverObject, driver_name) as u32;
    // SAFETY: the block just made: the name's UNICODE_STRING in the object, its units in the
    // room past the object.
    unsafe {
        place_string(
            block + names,
            block + size_of::<DriverObject>() as u32,
            name.units(),
            room,
        )
    };
    Some(block)
}

/// The mapped image entered and registered: the DRIVER_OBJECT made over `image_path` and
/// `registry`, the driver slotted and named `\Driver\<own>`, DriverEntry called — with the
/// service key's path in the driver's block, or 0 when `registry` is empty (the boot's load:
/// the recorded null registry path) — and the driver's devices readied once it returns. Each
/// step goes to `report` (NtLoadDriver discards it; the boot wiring reports to COM1). The
/// driver object's address on success; on failure nothing is left mapped, slotted or named.
fn enter_image(
    image: MappedImage,
    name: ObName,
    own: &ObName,
    image_path: &[u16],
    registry: &[u16],
    report: &mut dyn FnMut(core::fmt::Arguments<'_>),
) -> Result<u32, NtStatus> {
    let driver = match make_driver_object(&image, &name, own, image_path, registry) {
        Some(driver) => driver,
        None => {
            loader::unmap_driver_image(&image);
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        }
    };
    // Its slot, then its name (IopLoadDriver's ObInsertObject, permanent): one load at a time
    // (the load lock), so the name checked free by the caller is still free.
    let slot = with_io(|io| {
        let slot = io.drivers.iter().position(Option::is_none)?;
        io.drivers[slot] = Some(DriverSlot {
            object: driver,
            image,
            name,
        });
        Some(slot)
    })
    .filter(|&slot| {
        let named =
            crate::ob::locked(|directory| directory.name_driver(&mut driver_path(&name), driver));
        if named.is_err() {
            with_io(|io| io.drivers[slot] = None);
        }
        named.is_ok()
    });
    let Some(slot) = slot else {
        // SAFETY: the driver's block, just made and named by nothing (no slot took it).
        unsafe { release(driver) };
        loader::unmap_driver_image(&image);
        return Err(STATUS_INSUFFICIENT_RESOURCES);
    };
    // SAFETY: the image's entry point, DriverEntry(DriverObject, RegistryPath).
    let entry = unsafe { routine::<DriverEntryRoutine>(image.entry_va) };
    // The registry path DriverEntry is handed: the service key's path in the driver's block,
    // or 0 for the boot's load (an empty registry — the recorded null path).
    let registry_path = if registry.is_empty() {
        0
    } else {
        driver + REGISTRY_PATH_AT
    };
    // SAFETY: the driver's routine, taken unchecked as Windows takes it, handed its object and
    // its registry path.
    let status = NtStatus(as_worker(|| unsafe { entry(driver, registry_path) }) as u32);
    report(format_args!("DriverEntry returned {:#x}", status.0));
    if nt_error(status) {
        forget_driver(slot as u16);
        return Err(status);
    }
    // IopReadyDeviceObjects: the driver's devices are ready once DriverEntry returns.
    with_io(|_| {
        // SAFETY: the driver's object and its devices (see `at`).
        let mut device = unsafe { at::<DriverObject>(driver) }.device_object;
        let mut hops = 0;
        while device != 0 && hops < 1024 {
            // SAFETY: a device on the driver's list.
            let object = unsafe { at::<DeviceObject>(device) };
            object.flags &= !DO_DEVICE_INITIALIZING;
            device = object.next_device;
            hops += 1;
        }
    });
    report(format_args!("driver registered (object at {driver:#x})"));
    Ok(driver)
}

/// Where the driver's block keeps its parts.
const EXTENSION_AT: u32 = 0xA8;
const MODULE_AT: u32 = 0xC0;
const HARDWARE_AT: u32 = 0xF8;
const REGISTRY_PATH_AT: u32 = 0x100;
const STRINGS_AT: u32 = 0x108;

/// The hardware database's key, as every DRIVER_OBJECT names it.
const HARDWARE_DATABASE: &str = "\\REGISTRY\\MACHINE\\HARDWARE\\DESCRIPTION\\SYSTEM";

/// The driver's block: its DRIVER_OBJECT (every MajorFunction entry the I/O manager's
/// refusal), its DRIVER_EXTENSION (ServiceKeyName), its module record, and the strings they
/// name: the driver's name, the service key's, the RegistryPath, the hardware database's.
fn make_driver_object(
    image: &MappedImage,
    name: &ObName,
    service: &ObName,
    image_path: &[u16],
    registry: &[u16],
) -> Option<u32> {
    let mut hardware = [0u16; 48];
    let hardware_length = ascii_into(&mut hardware, HARDWARE_DATABASE.as_bytes());
    let hardware = &hardware[..hardware_length];
    let base_name = image_path
        .rsplit(|&unit| unit == SEPARATOR)
        .next()
        .unwrap_or(image_path);
    let strings = [
        name.units(),
        service.units(),
        registry,
        hardware,
        image_path,
        base_name,
    ];
    let room: usize = strings.iter().map(|units| units.len() * 2 + 2).sum();
    let block = allocate(STRINGS_AT as usize + room)?;
    let mut at_string = block + STRINGS_AT;
    let mut place = |string: u32, units: &[u16], room: usize| {
        // SAFETY: the block just made: each string's UNICODE_STRING at its part's offset, and
        // every string's units, NUL's room too, in the room past STRINGS_AT counted above.
        unsafe { place_string(string, at_string, units, room) };
        at_string += (units.len() * 2 + 2) as u32;
    };
    // SAFETY: the block just made (see `at`): the DRIVER_OBJECT at its start, its parts at
    // their offsets.
    let driver = unsafe { at::<DriverObject>(block) };
    driver.kind = IO_TYPE_DRIVER;
    driver.size = size_of::<DriverObject>() as u16;
    driver.flags = DRVO_LEGACY_DRIVER;
    driver.driver_start = image.base;
    driver.driver_size = image.size;
    driver.driver_section = block + MODULE_AT;
    driver.driver_extension = block + EXTENSION_AT;
    driver.hardware_database = block + HARDWARE_AT;
    driver.driver_init = image.entry_va;
    driver.major_function = [invalid_device_request as *const () as u32; MAJOR_FUNCTIONS];
    let names = core::mem::offset_of!(DriverObject, driver_name) as u32;
    place(block + names, name.units(), name.units().len() * 2);
    // SAFETY: the extension inside the block.
    let extension = unsafe { at::<DriverExtension>(block + EXTENSION_AT) };
    extension.driver_object = block;
    let service_name =
        block + EXTENSION_AT + core::mem::offset_of!(DriverExtension, service_key_name) as u32;
    place(service_name, service.units(), service.units().len() * 2 + 2);
    place(block + REGISTRY_PATH_AT, registry, registry.len() * 2);
    place(block + HARDWARE_AT, hardware, hardware.len() * 2 + 2);
    // SAFETY: the module record inside the block.
    let module = unsafe { at::<ModuleEntry>(block + MODULE_AT) };
    module.dll_base = image.base;
    module.entry_point = image.entry_va;
    module.size_of_image = image.size;
    let full = block + MODULE_AT + core::mem::offset_of!(ModuleEntry, full_dll_name) as u32;
    let base = block + MODULE_AT + core::mem::offset_of!(ModuleEntry, base_dll_name) as u32;
    place(full, image_path, image_path.len() * 2 + 2);
    place(base, base_name, base_name.len() * 2 + 2);
    Some(block)
}

/// A driver's slot and name gone; its block and image too, unless devices of its remain
/// (they name it: kept, as Windows 2000 keeps a driver object its devices reference).
fn forget_driver(slot: u16) {
    let Some(driver) = with_io(|io| io.drivers[usize::from(slot)].take()) else {
        return;
    };
    let unnamed = crate::ob::locked(|directory| {
        directory.unname_io_object(crate::ob::ObjectType::Driver, driver.object)
    });
    if let Some(followup) = unnamed {
        crate::ob::finish(followup);
    }
    // SAFETY: the driver's object (see `at`): a device deleted while open stays on its list
    // until its last close, so the block and image stay for it.
    if with_io(|_| unsafe { at::<DriverObject>(driver.object) }.device_object) != 0 {
        crate::dbgprint::unhandled(
            "ntoskrnl",
            "IopDeleteDriver",
            format_args!("DriverName={}", Units(driver.name.units())),
            format_args!(
                "a driver whose devices outlive it keeps its image: their deletion with the \
                 driver is not yet implemented"
            ),
        );
        return;
    }
    // SAFETY: the driver's block, off the table and holding no device: nothing names it.
    unsafe { release(driver.object) };
    loader::unmap_driver_image(&driver.image);
}

/// NtUnloadDriver's work, for the service key `units` names (see [`super`]'s notes).
pub fn unload_driver(units: &[u16]) -> Result<(), NtStatus> {
    serialized(|| on_driver_stack(|| unload(units)))
}

fn unload(units: &[u16]) -> Result<(), NtStatus> {
    let (_, own) = service_key(units)?;
    let name = driver_name(&own).ok_or(STATUS_OBJECT_NAME_INVALID)?;
    let slot = driver_named(&name).ok_or(STATUS_OBJECT_NAME_NOT_FOUND)?;
    let object = with_io(|io| io.drivers[usize::from(slot)].map(|driver| driver.object))
        .ok_or(STATUS_OBJECT_NAME_NOT_FOUND)?;
    let now = with_io(|_| {
        // SAFETY: the driver's object (see `at`).
        let driver = unsafe { at::<DriverObject>(object) };
        // SAFETY: its device list, read inside this step of the I/O manager's.
        let devices = unsafe { weights(driver.device_object) };
        check_unload(&mut driver.flags, driver.driver_unload != 0, devices)
    })?;
    if now {
        // SAFETY: the loaded driver's object, its DriverUnload set (`check_unload`), unloaded
        // once under the load lock.
        unsafe { run_unload(object) };
    }
    Ok(())
}

/// The unload itself, DRVO_UNLOAD_INVOKED set (by [`check_unload`] or [`unload_due`]):
/// DriverUnload run as the System process's worker, then the driver's name gone (a second
/// NtUnloadDriver's STATUS_OBJECT_NAME_NOT_FOUND) and its block and image with it.
///
/// # Safety
///
/// `object` is a loaded driver's DRIVER_OBJECT whose DriverUnload is set, unloaded once.
pub(super) unsafe fn run_unload(object: u32) {
    // SAFETY: the caller's contract: the driver's object (see `at`).
    let address = unsafe { at::<DriverObject>(object) }.driver_unload;
    // SAFETY: the caller's contract: its DriverUnload(DriverObject), set.
    let unload = unsafe { routine::<UnloadRoutine>(address) };
    // SAFETY: the driver's routine, taken unchecked as Windows takes it, handed its object.
    as_worker(|| unsafe { unload(object) });
    let slot = with_io(|io| {
        io.drivers
            .iter()
            .position(|slot| slot.is_some_and(|driver| driver.object == object))
    });
    if let Some(slot) = slot {
        forget_driver(slot as u16);
    }
}

/// RtlWriteRegistryValue's work, RTL_REGISTRY_ABSOLUTE: `value` of `key` (an absolute path,
/// which must exist) set to `data` of type `kind`.
pub fn write_registry_value(
    path: &[u16],
    value: &[u16],
    kind: u32,
    data: &[u8],
) -> Result<(), NtStatus> {
    if !starts_with(path, REGISTRY) {
        return Err(STATUS_OBJECT_NAME_NOT_FOUND);
    }
    let mut below = [0u16; MAX_PATH];
    let length = registry_path_below_root(&path[REGISTRY.len()..], &mut below)
        .ok_or(STATUS_OBJECT_NAME_INVALID)?;
    let now = crate::time::system_filetime();
    crate::cm::storing(|registry| {
        let key = registry.open(registry.root(), &below[..length])?;
        registry.set_bytes(key, value, kind, data, now)
    })
}

/// Units shown as text, for a stub's line.
struct Units<'a>(&'a [u16]);

impl core::fmt::Display for Units<'_> {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        out.write_str("\"")?;
        for unit in char::decode_utf16(self.0.iter().copied()) {
            core::fmt::Write::write_char(out, unit.unwrap_or('?'))?;
        }
        out.write_str("\"")
    }
}
