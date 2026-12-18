//! The ntoskrnl.exe-named entry points the FSD contract's drivers import
//! (`kernel/exports.toml`'s natives for this slice): each one's `f2k_export_<name>` body,
//! stdcall, over the file-system registry, the device-stack helpers and the mount flow
//! ([`super::fsd`]) and the I/O manager ([`super::io`]). The kernel's image exports them by
//! name at their ordinals, and the `.sys` loader snaps a loaded driver's imports to them
//! ([`super::loader`]). The F2K-internal `F2kBootVolumeDevice` / `F2kSetMountedVolume` /
//! `F2kBootPartitionDevice` / `F2kKernelSpine` hand-over entries ride beside them as `internal`
//! records: named in the image's export directory, but not Windows 2000 exports.

// The bodies are `#[no_mangle]` symbols the image's export directory names; nothing in the
// kernel calls them by path but the boot wiring (the boot's own device goes through the same
// `IoCreateDevice` body a driver's does), so the target module is crate-visible.
#[cfg(target_arch = "x86")]
pub(crate) mod target {
    use super::super::{fsd, io};
    use crate::status::*;

    /// The status a body returns: its code's bits, as an NTSTATUS's.
    fn status(result: Result<(), NtStatus>) -> i32 {
        match result {
            Ok(()) => STATUS_SUCCESS.0 as i32,
            Err(status) => status.0 as i32,
        }
    }

    /// IoCreateDevice(DriverObject, DeviceExtensionSize, DeviceName, DeviceType,
    /// DeviceCharacteristics, Exclusive, DeviceObject): the device made, its address in
    /// *DeviceObject; NULL there when it is refused.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_IoCreateDevice(
        driver: u32,
        extension: u32,
        name: u32,
        device_type: u32,
        characteristics: u32,
        exclusive: u8,
        device: *mut u32,
    ) -> i32 {
        // SAFETY: the export's contract: the driver's UNICODE_STRING, unchecked, as Windows takes
        // it: a bad one faults the kernel on the driver's behalf.
        let named = (name != 0).then(|| unsafe { io::counted(name) });
        let request = io::DeviceRequest {
            driver,
            extension,
            name: named,
            device_type,
            characteristics,
            exclusive: exclusive != 0,
        };
        // SAFETY: the export's contract: the driver's own DRIVER_OBJECT, unchecked as above.
        let made = unsafe { io::create_device(&request) };
        // SAFETY: the driver's out parameter.
        unsafe { *device = *made.as_ref().unwrap_or(&0) };
        status(made.map(|_| ()))
    }

    /// IoAttachDeviceToDeviceStack(SourceDevice, TargetDevice): the device the source is now
    /// attached to (the top of the target's stack); NULL when it is attached already.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_IoAttachDeviceToDeviceStack(
        source: u32,
        target: u32,
    ) -> u32 {
        // SAFETY: the export's contract: the driver's DEVICE_OBJECTs, unchecked, as Windows
        // takes them: a bad one faults the kernel on the driver's behalf.
        unsafe { fsd::attach_to_device_stack(source, target) }
    }

    /// IoRegisterFileSystem(DeviceObject), void: the file system's control device object on the
    /// registry ([`fsd::register_file_system`]); NULL is refused (`STATUS_INVALID_PARAMETER`):
    /// a mount would send its packet to address 0.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_IoRegisterFileSystem(device: u32) {
        fsd::register_file_system(device);
    }

    /// IoUnregisterFileSystem(DeviceObject), void: the control device object off the registry
    /// ([`fsd::unregister_file_system`]).
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_IoUnregisterFileSystem(device: u32) {
        fsd::unregister_file_system(device);
    }

    /// F2kBootVolumeDevice(): an F2K-internal entry point (`internal` in kernel/exports.toml):
    /// the boot volume's device object, handed to a loaded file system; 0 when the boot set none.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_F2kBootVolumeDevice() -> u32 {
        fsd::boot_volume_device()
    }

    /// F2kSetMountedVolume(Volume), F2K-internal: the volume a loaded file system mounted, handed
    /// back to the kernel (a raw pointer across the image boundary, both sides compiling the
    /// same driver crate — the recorded seam).
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_F2kSetMountedVolume(volume: u32) {
        fsd::set_mounted_volume(volume);
    }

    /// F2kBootPartitionDevice(), an F2K-internal entry point (`internal` in kernel/exports.toml):
    /// the address of the boot partition's hand-over slot, which holds the partition's block
    /// device reference for a loaded file system to read ([`fsd::boot_partition_address`]); 0
    /// when the boot set none.
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_F2kBootPartitionDevice() -> u32 {
        fsd::boot_partition_address()
    }

    /// F2kKernelSpine(), an F2K-internal entry point (`internal` in kernel/exports.toml): the
    /// address of the static holding the kernel's spine as a fat pointer, which a loaded driver
    /// image installs into its own copy of the ddk crate at its DriverEntry
    /// ([`crate::fs::bootvol::KERNEL_SPINE`]'s hand-over; the image's copy starts empty, so its
    /// shared crates' reaches — a mount's sector-cache storage — would otherwise find no pool).
    #[no_mangle]
    pub extern "stdcall" fn f2k_export_F2kKernelSpine() -> u32 {
        core::ptr::addr_of!(crate::fs::bootvol::KERNEL_SPINE) as u32
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    /// The FSD contract's records in kernel/exports.toml pin their bodies here: each of
    /// IoCreateDevice, IoAttachDeviceToDeviceStack, IoRegisterFileSystem,
    /// IoUnregisterFileSystem, F2kBootVolumeDevice, F2kSetMountedVolume,
    /// F2kBootPartitionDevice and F2kKernelSpine is implemented as a native whose
    /// `f2k_export_<body>` symbol this file defines, in a known group; the four F2k* hand-over
    /// entries are internal (not Windows 2000 exports) at their pinned F2K-own ordinals, and the
    /// IoRegister/IoUnregister pair keeps its platform ordinals from the catalogued seed.
    #[test]
    fn the_fsd_contracts_records_pin_their_bodies_here() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let spec_text =
            std::fs::read_to_string(manifest.join("exports.toml")).expect("the spec reads");
        let source_text =
            std::fs::read_to_string(manifest.join("src/dev/exports.rs")).expect("this file reads");

        let quoted = |line: &str, key: &str| -> Option<String> {
            let at = line.find(key)? + key.len();
            let rest = line[at..].trim_start();
            let rest = rest.strip_prefix('"')?;
            let end = rest.find('"')?;
            Some(rest[..end].to_string())
        };

        // The spec's records, parsed line by line as the HAL surface's test does: each
        // [[export]] block's keys, in file order.
        let mut groups: Vec<String> = Vec::new();
        let mut records: Vec<Vec<(String, String)>> = Vec::new();
        let mut current: Option<Vec<(String, String)>> = None;
        for line in spec_text.lines() {
            let line = line.trim();
            if line.starts_with("[[group]]") {
                current = None;
            } else if line.starts_with("[[export]]") {
                if let Some(record) = current.take() {
                    records.push(record);
                }
                current = Some(Vec::new());
            } else if let Some(key) = quoted(line, "key = ") {
                if current.is_none() {
                    groups.push(key);
                }
            } else if let Some(record) = current.as_mut() {
                for key in ["name", "group", "ordinal", "internal"] {
                    if let Some(value) = quoted(line, &format!("{key} = ")) {
                        record.push((key.to_string(), value));
                        continue;
                    }
                    if line.starts_with(&format!("{key} = ")) {
                        record.push((
                            key.to_string(),
                            line[format!("{key} = ").len()..].trim().to_string(),
                        ));
                    }
                }
                if let Some(body) = quoted(line, "native = ") {
                    record.push(("native".to_string(), body));
                }
            }
        }
        if let Some(record) = current.take() {
            records.push(record);
        }

        let find = |name: &str| -> Vec<(String, String)> {
            records
                .iter()
                .find(|record| {
                    record
                        .iter()
                        .any(|(key, value)| key == "name" && value == name)
                })
                .unwrap_or_else(|| panic!("{name}: no record in exports.toml"))
                .clone()
        };
        let field = |record: &[(String, String)], key: &str| -> Option<String> {
            record
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };

        // The four ntoskrnl-named entry points, implemented as natives over this file's bodies.
        for (name, ordinal) in [
            ("IoCreateDevice", Some("301")),
            ("IoAttachDeviceToDeviceStack", Some("283")),
            ("IoRegisterFileSystem", Some("375")),
            ("IoUnregisterFileSystem", Some("411")),
        ] {
            let record = find(name);
            assert_eq!(field(&record, "group").as_deref(), Some("io"), "{name}");
            let body = field(&record, "native")
                .unwrap_or_else(|| panic!("{name}: no native body in its record"));
            assert_eq!(
                field(&record, "ordinal").as_deref(),
                ordinal,
                "{name}: its ordinal"
            );
            let symbol = format!("f2k_export_{body}");
            assert!(
                source_text.contains(&symbol),
                "{name}: its body {symbol} is defined in dev/exports.rs"
            );
            assert!(
                groups.contains(&"io".to_string()),
                "the io group is declared"
            );
        }

        // The F2K-internal hand-over entries: internal, in the f2k group, bodies here, each at its
        // pinned F2K-own ordinal (past the platform's table).
        for (name, ordinal) in [
            ("F2kBootVolumeDevice", "1225"),
            ("F2kSetMountedVolume", "1226"),
            ("F2kBootPartitionDevice", "1227"),
            ("F2kKernelSpine", "1228"),
        ] {
            let record = find(name);
            assert_eq!(field(&record, "group").as_deref(), Some("f2k"), "{name}");
            assert_eq!(
                field(&record, "internal").as_deref(),
                Some("true"),
                "{name}: internal, not a Windows 2000 export"
            );
            assert_eq!(
                field(&record, "ordinal").as_deref(),
                Some(ordinal),
                "{name}: its pinned F2K-own ordinal"
            );
            let body = field(&record, "native")
                .unwrap_or_else(|| panic!("{name}: no native body in its record"));
            let symbol = format!("f2k_export_{body}");
            assert!(
                source_text.contains(&symbol),
                "{name}: its body {symbol} is defined in dev/exports.rs"
            );
        }
        assert!(
            groups.contains(&"f2k".to_string()),
            "the f2k group is declared"
        );
    }
}
