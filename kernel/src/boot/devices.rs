//! The boot's driver load and the general volume's mount through the loaded driver: the
//! `fastfat.sys` boot module's image — or the volume's `/fastfat.sys` when the loader carried no
//! module — loaded through the `.sys` loader, DriverEntry called with a null registry path, the
//! driver registered, and the general volume mounted through it: the boot partition's disk
//! device (created through the same `IoCreateDevice` body a driver's device goes through, owned
//! by the boot's own driver object) as the mount's target, the file-system registry's mount flow
//! sending the packet, and the mounted volume handed back through `F2kSetMountedVolume`
//! switching the file services to it. Each step is reported on COM1.
//!
//! The flow runs over [`Wiring`] seams, so the host tests pin it and each step's failure mode;
//! the target implementation wires the real steps. Recorded seams: the registry path passed to
//! DriverEntry is null; the driver is never unloaded; the load and the mount run single-threaded
//! in the boot; any RETURNED failure leaves the bootstrap reader serving the file services (a
//! boot without the loaded driver is normal) — an image-internal panic is not a returned failure:
//! the image reports it on COM1 and halts (its panic handler) — and the bootstrap reader keeps
//! serving the boot's own reads.

use core::fmt;

use super::handoff::BootRecord;
use crate::status::{NtStatus, STATUS_UNSUCCESSFUL};

/// Where the boot's driver image comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageSource {
    /// The `fastfat.sys` boot module the loader carried.
    Module,
    /// The volume's `/fastfat.sys`, read through the bootstrap reader (no module was carried).
    VolumeFile,
}

/// The source the boot record gives: the `fastfat.sys` module when the loader carried one, else
/// the volume's file.
pub fn image_source(record: &BootRecord) -> ImageSource {
    if record.sys_module().is_some() {
        ImageSource::Module
    } else {
        ImageSource::VolumeFile
    }
}

/// The boot wiring's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No driver image was obtainable: the bootstrap reader keeps serving.
    NoImage,
    /// The driver did not load: the bootstrap reader keeps serving.
    LoadFailed(NtStatus),
    /// The mount's target could not be made: the driver stays loaded, the bootstrap reader
    /// serves.
    NoTarget(NtStatus),
    /// The mount through the loaded driver failed or handed back no volume: the bootstrap
    /// reader keeps serving.
    MountFailed(NtStatus),
    /// The general volume is served by the loaded driver.
    Served,
}

/// The boot wiring's steps, over seams: the target implementation wires the real ones (the
/// loader, the I/O manager, the file-system registry, the general volume); the host tests' fake
/// pins the flow and each step's failure mode.
pub trait Wiring {
    /// The image bytes' holder (a pool block on target, a buffer on host).
    type Image: AsRef<[u8]>;

    /// The image bytes for `source`: the module's frames read through the scratch window, or
    /// the volume's file read through the bootstrap reader; none when the source has none. The
    /// source-specific steps are reported here.
    fn image(&mut self, source: ImageSource) -> Option<Self::Image>;

    /// The driver loaded and registered from `image` (mapped, relocated, imports resolved,
    /// DriverEntry called, registered); the driver object's address.
    fn load_driver(&mut self, image: &[u8]) -> Result<u32, NtStatus>;

    /// The boot partition's disk device, created through the same `IoCreateDevice` body a
    /// driver's device goes through, owned by the boot's own driver object.
    fn boot_disk_device(&mut self) -> Result<u32, NtStatus>;

    /// The boot volume's device and the boot partition handed over to the loaded file system.
    fn hand_over(&mut self, target: u32);

    /// The general volume mounted through the registered file systems on `target`: the claiming
    /// file system's control device.
    fn mount(&mut self, target: u32) -> Result<u32, NtStatus>;

    /// The mounted volume the loaded driver handed back, 0 when none.
    fn mounted_volume(&self) -> u32;

    /// The file services switched to the loaded driver's mounted volume.
    fn serve_loaded(&mut self, volume: u32);

    /// A read through the general volume proving it serves: a known file's size.
    fn proof(&mut self) -> Option<u32>;

    /// A step reported (the target: COM1, prefixed `sys-load: `; the host tests: captured).
    fn report(&mut self, line: fmt::Arguments<'_>);
}

/// Run the boot wiring over `wiring`: the image obtained from `source`, the driver loaded and
/// registered, the boot partition's disk device made and handed over, the general volume mounted
/// through the loaded driver and the file services switched to it — each step reported. Any
/// returned failure leaves the bootstrap reader serving the file services (an image panic
/// reports on COM1 and halts instead — see the module notes).
pub fn run<W: Wiring>(wiring: &mut W, source: ImageSource) -> Outcome {
    let Some(image) = wiring.image(source) else {
        wiring.report(format_args!("no driver image; the bootstrap reader serves"));
        return Outcome::NoImage;
    };
    if let Err(status) = wiring.load_driver(image.as_ref()) {
        wiring.report(format_args!(
            "load failed ({status:?}); the bootstrap reader serves"
        ));
        return Outcome::LoadFailed(status);
    }
    let target = match wiring.boot_disk_device() {
        Ok(target) => target,
        Err(status) => {
            wiring.report(format_args!(
                "no mount target ({status:?}); the bootstrap reader serves"
            ));
            return Outcome::NoTarget(status);
        }
    };
    wiring.hand_over(target);
    wiring.report(format_args!(
        "boot volume device {target:#x} and the boot partition handed over"
    ));
    let claiming = match wiring.mount(target) {
        Ok(claiming) => claiming,
        Err(status) => {
            wiring.report(format_args!(
                "mount through the loaded driver failed ({status:?}); the bootstrap reader serves"
            ));
            return Outcome::MountFailed(status);
        }
    };
    wiring.report(format_args!(
        "mount through the loaded driver claimed by {claiming:#x}"
    ));
    let mounted = wiring.mounted_volume();
    if mounted == 0 {
        wiring.report(format_args!(
            "no volume handed back; the bootstrap reader serves"
        ));
        return Outcome::MountFailed(STATUS_UNSUCCESSFUL);
    }
    wiring.serve_loaded(mounted);
    wiring.report(format_args!(
        "general volume served by the loaded driver (volume at {mounted:#x})"
    ));
    match wiring.proof() {
        Some(size) => wiring.report(format_args!(
            "general volume reads HELLO.EXE ({size} bytes)"
        )),
        None => wiring.report(format_args!("general volume proof read failed")),
    }
    Outcome::Served
}
// --- On target: the steps wired to the real ones ------------------------------------------------

#[cfg(target_arch = "x86")]
pub use target::devices;

#[cfg(target_arch = "x86")]
mod target {
    use core::ops::Range;

    use super::*;
    use crate::boot::handoff;
    use crate::dev::{fsd, io};
    use crate::mem::phys::PhysAddr;
    use crate::mem::{bootmem, paging, pool};

    /// The boot wiring, wired to the real steps.
    struct Boot;

    /// The image bytes: a pool block.
    struct Image(pool::Block);

    impl AsRef<[u8]> for Image {
        fn as_ref(&self) -> &[u8] {
            self.0.as_ref()
        }
    }

    impl Wiring for Boot {
        type Image = Image;

        fn image(&mut self, source: ImageSource) -> Option<Image> {
            match source {
                ImageSource::Module => {
                    let bytes = bootmem::sys_module()?;
                    self.report(format_args!(
                        "fastfat.sys module found ({} bytes at {:#x})",
                        bytes.end.as_u64() - bytes.start.as_u64(),
                        bytes.start.get()
                    ));
                    read_frames(bytes).map(Image)
                }
                ImageSource::VolumeFile => {
                    self.report(format_args!(
                        "no fastfat.sys module; reading /fastfat.sys from the boot volume"
                    ));
                    let mut path = [0u16; 32];
                    let length = rtl::cstr::ascii_into(&mut path, b"\\??\\C:\\fastfat.sys");
                    crate::nt::file::read_whole_file(&path[..length])
                        .ok()
                        .map(Image)
                }
            }
        }

        fn load_driver(&mut self, image: &[u8]) -> Result<u32, NtStatus> {
            io::load_boot_driver(image, "Fastfat", &mut |line| self.report(line))
        }

        fn boot_disk_device(&mut self) -> Result<u32, NtStatus> {
            io::boot_disk_device("F2kBoot")
        }

        fn hand_over(&mut self, target: u32) {
            // The partition first: its slot's address is handed over only once the slot holds
            // the device (fsd::boot_partition_address's contract).
            if let Some(partition) = crate::block::registry::registry().boot_volume() {
                fsd::set_boot_partition(partition);
            }
            fsd::set_boot_volume_device(target);
        }

        fn mount(&mut self, target: u32) -> Result<u32, NtStatus> {
            // SAFETY: the target device, made above and kept alive by the boot (the driver is
            // never unloaded — a recorded seam).
            unsafe { fsd::mount_boot_volume(target) }
        }

        fn mounted_volume(&self) -> u32 {
            fsd::mounted_volume()
        }

        fn serve_loaded(&mut self, volume: u32) {
            crate::fs::volume::serve_loaded(volume);
        }

        fn proof(&mut self) -> Option<u32> {
            crate::fs::volume::with_volume(|volume| {
                crate::fs::fat32::lookup::lookup(volume, b"hello.exe")
                    .ok()
                    .map(|file| file.size)
            })?
        }

        fn report(&mut self, line: fmt::Arguments<'_>) {
            crate::klog!(Debug, "boot", "sys-load: {}", line);
        }
    }

    /// The module's frames read through the scratch window into a pool block, a page's piece at
    /// a time (as the RAM disk reads its module).
    fn read_frames(bytes: Range<PhysAddr>) -> Option<pool::Block> {
        let len = usize::try_from(bytes.end.as_u64().checked_sub(bytes.start.as_u64())?).ok()?;
        let mut block = pool::allocate(len)?;
        let mut offset = 0;
        while offset < len {
            let address = PhysAddr::new((bytes.start.as_u64() + offset as u64) as u32);
            let piece = ((paging::PAGE_SIZE as u64 - u64::from(address.page_offset())) as usize)
                .min(len - offset);
            paging::read_frame(
                address.pfn().addr(),
                address.page_offset() as usize,
                &mut block.as_mut()[offset..offset + piece],
            );
            offset += piece;
        }
        Some(block)
    }

    /// The boot's driver load and the general volume's mount through the loaded driver, run once
    /// in the boot volume's subsystem, after the bootstrap mount. Each step is reported on COM1;
    /// any returned failure leaves the bootstrap reader serving the file services.
    pub fn devices() {
        run(&mut Boot, image_source(handoff::record()));
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;
    use crate::boot::handoff::{BootModule, Protocol};
    use crate::status::STATUS_INSUFFICIENT_RESOURCES;

    /// A fake wiring: the steps it was asked (in order), the lines reported, and the answers it
    /// gives.
    struct Fake {
        steps: Vec<&'static str>,
        lines: Vec<String>,
        image: Option<Vec<u8>>,
        load: Result<u32, NtStatus>,
        target: Result<u32, NtStatus>,
        mount: Result<u32, NtStatus>,
        mounted: u32,
        proof: Option<u32>,
        handed: Vec<u32>,
        served: Vec<u32>,
    }

    impl Fake {
        fn answering() -> Fake {
            Fake {
                steps: Vec::new(),
                lines: Vec::new(),
                image: Some(vec![0x41; 64]),
                load: Ok(0xD000),
                target: Ok(0xB001),
                mount: Ok(0xC0DE),
                mounted: 0xC681_2340,
                proof: Some(1234),
                handed: Vec::new(),
                served: Vec::new(),
            }
        }
    }

    impl Wiring for Fake {
        type Image = Vec<u8>;

        fn image(&mut self, source: ImageSource) -> Option<Vec<u8>> {
            self.steps.push("image");
            self.report(format_args!("image from {source:?}"));
            self.image.clone()
        }

        fn load_driver(&mut self, image: &[u8]) -> Result<u32, NtStatus> {
            self.steps.push("load");
            assert!(!image.is_empty());
            self.load
        }

        fn boot_disk_device(&mut self) -> Result<u32, NtStatus> {
            self.steps.push("target");
            self.target
        }

        fn hand_over(&mut self, target: u32) {
            self.steps.push("hand_over");
            self.handed.push(target);
        }

        fn mount(&mut self, target: u32) -> Result<u32, NtStatus> {
            self.steps.push("mount");
            assert_eq!(target, 0xB001);
            self.mount
        }

        fn mounted_volume(&self) -> u32 {
            self.mounted
        }

        fn serve_loaded(&mut self, volume: u32) {
            self.steps.push("serve");
            self.served.push(volume);
        }

        fn proof(&mut self) -> Option<u32> {
            self.steps.push("proof");
            self.proof
        }

        fn report(&mut self, line: fmt::Arguments<'_>) {
            self.lines.push(format!("sys-load: {line}"));
        }
    }

    /// The source the record gives: the module when the loader carried one, else the volume's
    /// file.
    #[test]
    fn the_source_is_the_module_when_carried_else_the_volume_file() {
        let module = |line: &[u8]| BootModule {
            line: BootRecord::text(line),
            ..BootModule::default()
        };
        let mut carried = BootRecord::new(Protocol::Multiboot2);
        carried.modules.push(module(b"fastfat.sys"));
        assert_eq!(image_source(&carried), ImageSource::Module);
        let mut bare = BootRecord::new(Protocol::Multiboot1);
        bare.modules.push(module(b"disk.img f2k-disk"));
        assert_eq!(image_source(&bare), ImageSource::VolumeFile);
    }

    /// The whole chain on success: each step in order, each reported, the hand-over and the
    /// switch made, and the proof read through the general volume.
    #[test]
    fn the_chain_runs_end_to_end_and_reports_each_step() {
        let mut fake = Fake::answering();
        assert_eq!(run(&mut fake, ImageSource::Module), Outcome::Served);
        assert_eq!(
            fake.steps,
            [
                "image",
                "load",
                "target",
                "hand_over",
                "mount",
                "serve",
                "proof"
            ]
        );
        assert_eq!(fake.handed, [0xB001]);
        assert_eq!(fake.served, [0xC681_2340]);
        assert_eq!(
            fake.lines,
            [
                "sys-load: image from Module",
                "sys-load: boot volume device 0xb001 and the boot partition handed over",
                "sys-load: mount through the loaded driver claimed by 0xc0de",
                "sys-load: general volume served by the loaded driver (volume at 0xc6812340)",
                "sys-load: general volume reads HELLO.EXE (1234 bytes)",
            ]
        );
    }

    /// Each returned-failure mode leaves the bootstrap reader serving: no image, a refused load,
    /// no mount target, a failed mount, and a mount that handed back no volume — each reported,
    /// and no later step asked.
    #[test]
    fn each_failure_leaves_the_bootstrap_reader_serving() {
        // No image obtainable.
        let mut fake = Fake {
            image: None,
            ..Fake::answering()
        };
        assert_eq!(run(&mut fake, ImageSource::VolumeFile), Outcome::NoImage);
        assert_eq!(fake.steps, ["image"]);
        assert_eq!(
            fake.lines,
            [
                "sys-load: image from VolumeFile",
                "sys-load: no driver image; the bootstrap reader serves"
            ]
        );

        // The load refused.
        let mut fake = Fake {
            load: Err(STATUS_INSUFFICIENT_RESOURCES),
            ..Fake::answering()
        };
        assert_eq!(
            run(&mut fake, ImageSource::Module),
            Outcome::LoadFailed(STATUS_INSUFFICIENT_RESOURCES)
        );
        assert_eq!(fake.steps, ["image", "load"]);
        assert!(fake.handed.is_empty() && fake.served.is_empty());
        assert_eq!(
            fake.lines.last().unwrap(),
            "sys-load: load failed (NtStatus(0xc000009a)); the bootstrap reader serves"
        );

        // No mount target.
        let mut fake = Fake {
            target: Err(STATUS_INSUFFICIENT_RESOURCES),
            ..Fake::answering()
        };
        assert_eq!(
            run(&mut fake, ImageSource::Module),
            Outcome::NoTarget(STATUS_INSUFFICIENT_RESOURCES)
        );
        assert_eq!(fake.steps, ["image", "load", "target"]);
        assert!(fake.handed.is_empty() && fake.served.is_empty());

        // The mount through the loaded driver failed.
        let mut fake = Fake {
            mount: Err(STATUS_INSUFFICIENT_RESOURCES),
            ..Fake::answering()
        };
        assert_eq!(
            run(&mut fake, ImageSource::Module),
            Outcome::MountFailed(STATUS_INSUFFICIENT_RESOURCES)
        );
        assert_eq!(
            fake.steps,
            ["image", "load", "target", "hand_over", "mount"]
        );
        assert_eq!(fake.handed, [0xB001]);
        assert!(fake.served.is_empty());

        // The mount claimed but handed back no volume.
        let mut fake = Fake {
            mounted: 0,
            ..Fake::answering()
        };
        assert_eq!(
            run(&mut fake, ImageSource::Module),
            Outcome::MountFailed(STATUS_UNSUCCESSFUL)
        );
        assert!(fake.served.is_empty());
        assert_eq!(
            fake.lines.last().unwrap(),
            "sys-load: no volume handed back; the bootstrap reader serves"
        );
    }

    /// A proof read that fails does not undo the switch: the general volume is still the loaded
    /// driver's, and the failure is reported.
    #[test]
    fn a_failed_proof_read_is_reported_and_keeps_the_switch() {
        let mut fake = Fake {
            proof: None,
            ..Fake::answering()
        };
        assert_eq!(run(&mut fake, ImageSource::Module), Outcome::Served);
        assert_eq!(fake.served, [0xC681_2340]);
        assert_eq!(
            fake.lines.last().unwrap(),
            "sys-load: general volume proof read failed"
        );
    }
}
