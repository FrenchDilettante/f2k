//! The file-system registry and the mount flow, on the driver-model spine: the kernel side of
//! `IoRegisterFileSystem` / `IoUnregisterFileSystem` (a fixed-capacity registry of the
//! registered file systems' control device objects, in registration order), the device-object
//! creation and stack-attachment helpers (`IoCreateDevice` / `IoAttachDeviceToDeviceStack`'s
//! kernel sides), and [`mount_volume`], which sends an `IRP_MJ_FILE_SYSTEM_CONTROL` /
//! `IRP_MN_MOUNT_VOLUME` packet to each registered file system until one claims the volume,
//! else `STATUS_FS_DRIVER_REQUIRED` — there is no recognizer chain: the mount goes straight to
//! the registered file systems. IRP-only: fast I/O is the recorded seam (nothing reads the
//! `FastIoDispatch` table yet).
//!
//! The F2K-internal hand-over entries (`F2kBootVolumeDevice` / `F2kSetMountedVolume` /
//! `F2kBootPartitionDevice`, served by [`super::exports`]) cross here too: the boot volume's
//! device object and the boot partition's hand-over slot handed to a loaded file system, and
//! the volume it mounted handed back ([`VolumeHandOver`]).
//!
//! The boot wiring ([`crate::boot::devices`]) calls [`mount_boot_volume`] at boot once a
//! loaded file system has registered: the registry starts empty, and with no file system
//! registered the mount fails over to the bootstrap reader, so boots without the wiring are
//! unchanged.

// The boot wiring runs the mount flow and the hand-over; the items nothing on target calls yet
// (the slot's read side, read by the loaded image itself) stay for the host tests and the FSD
// exports, so the module's items are kept regardless of use.
#![allow(dead_code)]

use crate::dev::io;
use crate::dev::irp::IRP_MJ_FILE_SYSTEM_CONTROL;
use crate::dev::ntddk::{DevObjExtension, DeviceObject, IRP_SYNCHRONOUS_API, KERNEL_MODE};
use crate::status::*;

// --- The file-system-control minor codes (the documented IRP_MN_* values) -------------------

/// IRP_MN_MOUNT_VOLUME: the mount packet's minor code.
pub const IRP_MN_MOUNT_VOLUME: u8 = 0x01;
/// IRP_MN_VERIFY_VOLUME: the verify packet's (same major function, same shape).
pub const IRP_MN_VERIFY_VOLUME: u8 = 0x02;
/// IRP_MN_LOAD_FILE_SYSTEM: the recognizer chain's packet — the recorded seam, none exists.
pub const IRP_MN_LOAD_FILE_SYSTEM: u8 = 0x03;

/// VPB_MOUNTED: the flag the I/O manager sets on a volume's VPB once a file system claimed it.
pub const VPB_MOUNTED: u16 = 0x0001;

/// STATUS_FS_DRIVER_REQUIRED: no registered file system claimed the volume, and no recognizer
/// chain exists to load one (not yet in rtl's table; the kernel's own statuses name it here).
pub const STATUS_FS_DRIVER_REQUIRED: NtStatus = NtStatus(0xC000_019C);

// --- The registry ------------------------------------------------------------------------------

/// How many file systems can register at once.
pub const FILE_SYSTEMS: usize = 8;

/// The registered file systems' control device objects, in registration order: the order
/// [`mount_volume`] asks them in.
#[derive(Clone, Copy, Debug)]
pub struct FileSystems {
    devices: [u32; FILE_SYSTEMS],
    count: usize,
}

impl FileSystems {
    /// The empty registry.
    pub const fn new() -> Self {
        FileSystems {
            devices: [0; FILE_SYSTEMS],
            count: 0,
        }
    }

    /// `IoRegisterFileSystem`'s kernel side: the file system's control device object on the
    /// registry, last. Refused when it is NULL, registered already (both
    /// `STATUS_INVALID_PARAMETER` — a mount would send its packet to address 0), or the registry
    /// is full (`STATUS_INSUFFICIENT_RESOURCES`).
    pub fn register(&mut self, device: u32) -> Result<(), NtStatus> {
        if device == 0 || self.devices[..self.count].contains(&device) {
            return Err(STATUS_INVALID_PARAMETER);
        }
        if self.count >= FILE_SYSTEMS {
            return Err(STATUS_INSUFFICIENT_RESOURCES);
        }
        self.devices[self.count] = device;
        self.count += 1;
        Ok(())
    }

    /// `IoUnregisterFileSystem`'s kernel side: the device off the registry, the later ones
    /// shifting up into its place; `STATUS_INVALID_PARAMETER` when it is not registered.
    pub fn unregister(&mut self, device: u32) -> Result<(), NtStatus> {
        let Some(at) = self.devices[..self.count].iter().position(|&d| d == device) else {
            return Err(STATUS_INVALID_PARAMETER);
        };
        self.devices.copy_within(at + 1..self.count, at);
        self.count -= 1;
        self.devices[self.count] = 0;
        Ok(())
    }

    /// The registered control device objects, in registration order.
    pub fn devices(&self) -> &[u32] {
        &self.devices[..self.count]
    }
}

impl Default for FileSystems {
    fn default() -> Self {
        Self::new()
    }
}

// --- The mount packet --------------------------------------------------------------------------

/// The mount packet: `IRP_MJ_FILE_SYSTEM_CONTROL` with `IRP_MN_MOUNT_VOLUME`, synchronous, from
/// the kernel, its `Parameters.MountVolume` naming the volume's VPB and the target device object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MountPacket {
    pub major: u8,
    pub minor: u8,
    pub flags: u32,
    pub requestor_mode: u8,
    /// `Parameters.MountVolume`: the VPB, the target device object.
    pub parameters: [u32; 4],
}

/// The mount packet for the volume `vpb` on the device `target`.
pub fn mount_packet(vpb: u32, target: u32) -> MountPacket {
    MountPacket {
        major: IRP_MJ_FILE_SYSTEM_CONTROL,
        minor: IRP_MN_MOUNT_VOLUME,
        flags: IRP_SYNCHRONOUS_API,
        requestor_mode: KERNEL_MODE,
        parameters: [vpb, target, 0, 0],
    }
}

/// The I/O manager's request a mount packet becomes on the wire: the packet's major and minor
/// function, flags, requestor mode and parameters, with no buffer and no file object (a mount
/// is the I/O manager's own request). The kernel's link sends exactly this, so the minor
/// function reaches the stack location the file system's dispatch reads.
pub fn mount_request(packet: &MountPacket) -> io::Request {
    io::Request {
        major: packet.major,
        minor: packet.minor,
        flags: packet.flags,
        requestor_mode: packet.requestor_mode,
        user_buffer: 0,
        file_object: 0,
        parameters: packet.parameters,
    }
}

/// The seam a mount's packets go out through: the kernel's link on target (the packet sent as an
/// IRP down to the file system's control device, [`target`]), a fake in the tests.
pub trait MountLink {
    /// Send `packet` to the registered file system's control device `fs_device`: `Ok(true)` when
    /// its file-system-control dispatch claimed the volume (a success status), `Ok(false)` when
    /// it declined, and `Err(status)` when the packet could not be sent at all (the IRP arena ran
    /// out, the wait failed) — a failure of the mount itself, not of the file system, which the
    /// mount reports instead of asking the next one.
    fn send(&mut self, fs_device: u32, packet: &MountPacket) -> Result<bool, NtStatus>;
}

/// Mount the volume the device `target` carries: the mount packet to each registered file
/// system's control device, in registration order, until one claims the volume — the claiming
/// file system's device object. None claims: `STATUS_FS_DRIVER_REQUIRED` (no recognizer chain:
/// the mount goes straight to the registered file systems). A packet that cannot be sent is the
/// mount's own failure: its status is returned at once.
pub fn mount_volume<L: MountLink>(
    file_systems: &FileSystems,
    target: u32,
    vpb: u32,
    link: &mut L,
) -> Result<u32, NtStatus> {
    let packet = mount_packet(vpb, target);
    for fs_device in file_systems.devices() {
        match link.send(*fs_device, &packet)? {
            true => return Ok(*fs_device),
            false => {}
        }
    }
    Err(STATUS_FS_DRIVER_REQUIRED)
}

// --- The stack attachment ----------------------------------------------------------------------

/// `IoAttachDeviceToDeviceStack`'s kernel side over the objects themselves: `source` linked onto
/// the top of the target's stack (`top`, whose stack is `top_stack` locations): its
/// `AttachedDevice`, its `StackSize` one past the top's, its extension's `AttachedTo`. The
/// device it is now attached to; `None` when it is attached already (Windows refuses that too).
pub fn link_device(
    source: &mut DeviceObject,
    extension: &mut DevObjExtension,
    top: u32,
    top_stack: u8,
) -> Option<u32> {
    if source.attached_device != 0 {
        return None;
    }
    source.attached_device = top;
    source.stack_size = top_stack.saturating_add(1);
    extension.attached_to = top;
    Some(top)
}

// --- The boot/volume hand-over -----------------------------------------------------------------

/// The hand-over between the boot and a loaded file system, as raw pointers (the export
/// prototypes are F2K's minimal pointer-based ones): the boot volume's device object the boot
/// hands over (`F2kBootVolumeDevice`), and the volume the file system mounted, handed back
/// (`F2kSetMountedVolume`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VolumeHandOver {
    boot_volume_device: u32,
    mounted_volume: u32,
}

impl VolumeHandOver {
    /// Nothing handed over yet.
    pub const fn new() -> Self {
        VolumeHandOver {
            boot_volume_device: 0,
            mounted_volume: 0,
        }
    }

    /// The boot volume's device object handed over.
    pub fn set_boot_volume_device(&mut self, device: u32) {
        self.boot_volume_device = device;
    }

    /// `F2kBootVolumeDevice`'s answer: the boot volume's device object, 0 when none is set.
    pub fn boot_volume_device(&self) -> u32 {
        self.boot_volume_device
    }

    /// The mounted volume handed back (`F2kSetMountedVolume`).
    pub fn set_mounted_volume(&mut self, volume: u32) {
        self.mounted_volume = volume;
    }

    /// The mounted volume the file system handed back, 0 when none is set.
    pub fn mounted_volume(&self) -> u32 {
        self.mounted_volume
    }
}

// --- The boot partition's hand-over ------------------------------------------------------------

/// The boot partition's block device, handed to a loaded file system as a raw pointer:
/// `F2kBootPartitionDevice` answers the address of this slot, which holds the device reference
/// (a fat pointer — the device and its vtable, both in the kernel's image, which the loaded
/// image reaches all the same: both sides compile the same `drivers/ddk` crate). The boot sets
/// it once, before it hands over the boot volume's device; the image's mount reads it only
/// after (the load and the mount run single-threaded in the boot — a recorded seam).
pub struct PartitionSlot(
    core::cell::UnsafeCell<core::mem::MaybeUninit<&'static dyn crate::block::BlockDevice>>,
);

// SAFETY: the slot is written once by the boot, single-threaded, before its address is handed
// over, and read only after; the reference it holds is a shared static's device.
unsafe impl Sync for PartitionSlot {}

impl PartitionSlot {
    /// An empty slot.
    pub const fn new() -> Self {
        PartitionSlot(core::cell::UnsafeCell::new(core::mem::MaybeUninit::uninit()))
    }

    /// The boot partition's device set (the boot's hand-over).
    pub fn set(&self, device: &'static dyn crate::block::BlockDevice) {
        // SAFETY: the boot writes the slot once, before any reader (see the struct's notes).
        unsafe { *self.0.get() = core::mem::MaybeUninit::new(device) };
    }

    /// The slot's address, what `F2kBootPartitionDevice` hands over (a `usize`: the target is
    /// 32-bit, where it is the export's `u32` whole; the host tests read through it at full
    /// width).
    pub fn address(&self) -> usize {
        self.0.get() as usize
    }

    /// The device the slot at `address` holds (the image's side of the hand-over): none when
    /// the address is 0 (the boot handed over no partition).
    ///
    /// # Safety
    ///
    /// A nonzero `address` is a [`PartitionSlot`] the boot has set: the boot hands the address
    /// over only once the slot holds the device (see [`target::boot_partition_address`]).
    pub unsafe fn read(address: usize) -> Option<&'static dyn crate::block::BlockDevice> {
        if address == 0 {
            return None;
        }
        // SAFETY: the caller's contract: a nonzero address is a slot the boot has set (see the
        // struct's notes), holding the device reference at its address.
        Some(unsafe { *(address as *const &'static dyn crate::block::BlockDevice) })
    }
}

// --- On target: the registry's static, the hand-over's, and the kernel's mount link --------------

#[cfg(target_arch = "x86")]
pub use target::*;

#[cfg(target_arch = "x86")]
mod target {
    use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use super::*;
    use crate::dev::io::{self, at, with_io};
    use crate::dev::ntddk::Vpb;
    use crate::level::{self, High, LevelCell};
    use crate::sched::wait::WaitMode;

    /// The registered file systems, at the high level like the I/O manager's own tables.
    static FILE_SYSTEMS: LevelCell<High, FileSystems> = LevelCell::new(FileSystems::new());

    /// The hand-over's state: single-word stores and loads, so plain atomics.
    static BOOT_VOLUME_DEVICE: AtomicU32 = AtomicU32::new(0);
    static MOUNTED_VOLUME: AtomicU32 = AtomicU32::new(0);

    /// `IoRegisterFileSystem`'s kernel side: the control device on the registry; a refusal (a
    /// duplicate or a full registry) is named on the debug port, as a bad driver argument is.
    pub fn register_file_system(device: u32) {
        let result = level::raised::<High, _>(|high| FILE_SYSTEMS.get(high).register(device));
        if let Err(status) = result {
            crate::dbgprint::unhandled(
                "ntoskrnl",
                "IoRegisterFileSystem",
                format_args!("DeviceObject={device:#x}"),
                format_args!("{status:?}: registered already or the registry is full"),
            );
        }
    }

    /// `IoUnregisterFileSystem`'s kernel side: the control device off the registry.
    pub fn unregister_file_system(device: u32) {
        let result = level::raised::<High, _>(|high| FILE_SYSTEMS.get(high).unregister(device));
        if let Err(status) = result {
            crate::dbgprint::unhandled(
                "ntoskrnl",
                "IoUnregisterFileSystem",
                format_args!("DeviceObject={device:#x}"),
                format_args!("{status:?}: not a registered file system"),
            );
        }
    }

    /// `IoAttachDeviceToDeviceStack`'s kernel side: `source` attached to the top of `target`'s
    /// stack (the last device of its `AttachedDevice` chain) — the device it is now attached to,
    /// 0 when it is attached already.
    ///
    /// # Safety
    ///
    /// `source` and `target` are DEVICE_OBJECTs the caller's driver made, unchecked, as Windows
    /// takes them: a bad one faults the kernel on the driver's behalf.
    pub unsafe fn attach_to_device_stack(source: u32, target: u32) -> u32 {
        with_io(|_| {
            // The top of the target's stack.
            let mut top = target;
            let mut hops = 0;
            loop {
                // SAFETY: the caller's contract: a device of the stack being walked.
                let object = unsafe { at::<DeviceObject>(top) };
                if object.attached_device == 0 || hops >= 1024 {
                    break;
                }
                top = object.attached_device;
                hops += 1;
            }
            // SAFETY: as above: the top's stack size, then the source and its extension.
            let top_stack = unsafe { at::<DeviceObject>(top) }.stack_size;
            // SAFETY: the caller's contract: the source device, in its block.
            let source_object = unsafe { at::<DeviceObject>(source) };
            // SAFETY: as above: its DEVOBJ_EXTENSION, in its block.
            let extension = unsafe { at::<DevObjExtension>(source_object.device_object_extension) };
            link_device(source_object, extension, top, top_stack).unwrap_or(0)
        })
    }

    /// `F2kBootVolumeDevice`'s kernel side: the boot volume's device object handed to a loaded
    /// file system, 0 when the boot set none.
    pub fn boot_volume_device() -> u32 {
        BOOT_VOLUME_DEVICE.load(Ordering::Relaxed)
    }

    /// The boot volume's device object, for the boot to hand over (the boot wiring's later
    /// slice calls this once).
    pub fn set_boot_volume_device(device: u32) {
        BOOT_VOLUME_DEVICE.store(device, Ordering::Relaxed);
    }

    /// The boot partition's hand-over slot.
    static BOOT_PARTITION: PartitionSlot = PartitionSlot::new();

    /// Whether the boot set the partition slot (an atomic word beside it: the slot's address is
    /// handed over only once it holds the device — the safety contract of [`PartitionSlot::read`]).
    static PARTITION_SET: AtomicBool = AtomicBool::new(false);

    /// The boot partition's block device, for the boot to hand over (the boot wiring calls
    /// this once, before it hands over the boot volume's device).
    pub fn set_boot_partition(device: &'static dyn crate::block::BlockDevice) {
        BOOT_PARTITION.set(device);
        PARTITION_SET.store(true, Ordering::Release);
    }

    /// `F2kBootPartitionDevice`'s kernel side: the address of the boot partition's hand-over
    /// slot, which a loaded file system reads the partition's block device reference from; 0
    /// when the boot set no partition (so a nonzero answer means the slot is initialized — the
    /// safety contract of [`PartitionSlot::read`]).
    pub fn boot_partition_address() -> u32 {
        if PARTITION_SET.load(Ordering::Acquire) {
            BOOT_PARTITION.address() as u32
        } else {
            0
        }
    }

    /// `F2kSetMountedVolume`'s kernel side: the volume a loaded file system mounted, handed back.
    pub fn set_mounted_volume(volume: u32) {
        MOUNTED_VOLUME.store(volume, Ordering::Relaxed);
    }

    /// The mounted volume handed back, 0 when none is set.
    pub fn mounted_volume() -> u32 {
        MOUNTED_VOLUME.load(Ordering::Relaxed)
    }

    /// The kernel's mount link: the packet as an IRP sent down to the file system's control
    /// device and waited for, in the caller's thread at the kernel's wait mode.
    struct KernelLink;

    impl MountLink for KernelLink {
        fn send(&mut self, fs_device: u32, packet: &MountPacket) -> Result<bool, NtStatus> {
            let request = mount_request(packet);
            // SAFETY: the registered file system's control device object, alive while it is
            // registered; a mount is the I/O manager's own request (no open counts it).
            let sent = unsafe { io::send(fs_device, &request, None, None) }?;
            let (outcome, _) = io::finish(sent, WaitMode::Kernel)?;
            Ok(outcome.status.is_success())
        }
    }

    /// Mount the volume the device `target` carries, through the registered file systems (the
    /// boot wiring calls this once). The claiming file system's control device, or
    /// `STATUS_FS_DRIVER_REQUIRED` when none claims; once one does, the volume's VPB is marked
    /// `VPB_MOUNTED`, as the I/O manager marks it.
    ///
    /// # Safety
    ///
    /// `target` is a DEVICE_OBJECT of a loaded driver's, which the caller keeps alive.
    pub unsafe fn mount_boot_volume(target: u32) -> Result<u32, NtStatus> {
        io::on_driver_stack(|| {
            // SAFETY: the caller's contract: the target device, whose VPB the packet names.
            let vpb = with_io(|_| unsafe { at::<DeviceObject>(target) }.vpb);
            // The registry snapshotted under its level, then the mount run outside it: a send
            // runs the file system's dispatch, which calls back into the I/O manager, and no
            // level bridge may be held across a driver's call.
            let file_systems = level::raised::<High, _>(|high| *FILE_SYSTEMS.get(high));
            let claiming = mount_volume(&file_systems, target, vpb, &mut KernelLink)?;
            with_io(|_| {
                // SAFETY: as above: the target's VPB, in its block.
                let device = unsafe { at::<DeviceObject>(target) };
                // SAFETY: as above: the VPB the target carries.
                let vpb = unsafe { at::<Vpb>(device.vpb) };
                vpb.flags |= VPB_MOUNTED;
            });
            Ok(claiming)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::*;

    /// A fake mount link: the packets it was sent (the file system's device and the packet), and
    /// the answers it gives, one per send (the last repeated): `Ok(true)` claims the volume,
    /// `Ok(false)` declines it, `Err(status)` fails the send itself.
    struct FakeLink {
        sent: Vec<(u32, MountPacket)>,
        answers: Vec<Result<bool, NtStatus>>,
    }

    impl FakeLink {
        fn new(answers: &[Result<bool, NtStatus>]) -> FakeLink {
            FakeLink {
                sent: Vec::new(),
                answers: answers.to_vec(),
            }
        }

        /// A link answering every packet with `answer`.
        fn always(answer: Result<bool, NtStatus>) -> FakeLink {
            FakeLink::new(&[answer])
        }
    }

    impl MountLink for FakeLink {
        fn send(&mut self, fs_device: u32, packet: &MountPacket) -> Result<bool, NtStatus> {
            self.sent.push((fs_device, *packet));
            let at = self.sent.len() - 1;
            *self.answers.get(at).unwrap_or(self.answers.last().unwrap())
        }
    }

    /// The link's answer for a dispatch that succeeded (it claimed the volume).
    fn claimed() -> Result<bool, NtStatus> {
        Ok(true)
    }

    /// The link's answer for a dispatch that declined the volume.
    fn declined() -> Result<bool, NtStatus> {
        Ok(false)
    }

    /// The registry: registration appends, unregistration shifts the later ones up, a duplicate
    /// or a missing device is refused, and a full registry is refused.
    #[test]
    fn the_registry_registers_and_unregisters_in_order() {
        let mut systems = FileSystems::new();
        assert!(systems.devices().is_empty());
        systems.register(0xA).unwrap();
        systems.register(0xB).unwrap();
        systems.register(0xC).unwrap();
        assert_eq!(systems.devices(), &[0xA, 0xB, 0xC]);
        // A duplicate is refused, changing nothing.
        assert_eq!(systems.register(0xB), Err(STATUS_INVALID_PARAMETER));
        assert_eq!(systems.devices(), &[0xA, 0xB, 0xC]);
        // NULL is refused too: a mount would send its packet to address 0.
        assert_eq!(systems.register(0), Err(STATUS_INVALID_PARAMETER));
        assert_eq!(systems.devices(), &[0xA, 0xB, 0xC]);
        // Unregistering the middle shifts the later one up.
        systems.unregister(0xB).unwrap();
        assert_eq!(systems.devices(), &[0xA, 0xC]);
        // Unregistering one that is not registered is refused.
        assert_eq!(systems.unregister(0xB), Err(STATUS_INVALID_PARAMETER));
        assert_eq!(systems.devices(), &[0xA, 0xC]);
        systems.unregister(0xA).unwrap();
        systems.unregister(0xC).unwrap();
        assert!(systems.devices().is_empty());
        // A full registry refuses the next one.
        for device in 0..FILE_SYSTEMS as u32 {
            systems.register(0x1000 + device).unwrap();
        }
        assert_eq!(
            systems.register(0xFFFF),
            Err(STATUS_INSUFFICIENT_RESOURCES),
            "the registry is full"
        );
        assert_eq!(systems.devices().len(), FILE_SYSTEMS);
    }

    /// The mount packet is an IRP_MJ_FILE_SYSTEM_CONTROL / IRP_MN_MOUNT_VOLUME packet,
    /// synchronous from the kernel, its Parameters.MountVolume naming the VPB and the target.
    #[test]
    fn the_mount_packet_is_a_file_system_control_mount_volume() {
        let packet = mount_packet(0x5678, 0x1234);
        assert_eq!(packet.major, IRP_MJ_FILE_SYSTEM_CONTROL);
        assert_eq!(packet.minor, IRP_MN_MOUNT_VOLUME);
        assert_eq!(packet.flags, IRP_SYNCHRONOUS_API);
        assert_eq!(packet.requestor_mode, KERNEL_MODE);
        assert_eq!(packet.parameters, [0x5678, 0x1234, 0, 0]);
    }

    /// The request a mount packet becomes on the wire carries the minor function: the stack
    /// location the file system's dispatch reads names IRP_MN_MOUNT_VOLUME, not the zero default
    /// (IRP_MN_USER_FS_REQUEST), which the packet's minor reaches through the request.
    #[test]
    fn the_mount_request_carries_the_packets_minor() {
        let packet = mount_packet(0x5678, 0x1234);
        let request = mount_request(&packet);
        assert_eq!(request.major, IRP_MJ_FILE_SYSTEM_CONTROL);
        assert_eq!(request.minor, IRP_MN_MOUNT_VOLUME);
        assert_eq!(request.flags, IRP_SYNCHRONOUS_API);
        assert_eq!(request.requestor_mode, KERNEL_MODE);
        assert_eq!(request.user_buffer, 0);
        assert_eq!(request.file_object, 0);
        assert_eq!(request.parameters, [0x5678, 0x1234, 0, 0]);
    }

    /// A mount with no file system registered needs a driver at once: no packet goes out, and
    /// the answer is STATUS_FS_DRIVER_REQUIRED.
    #[test]
    fn a_mount_with_no_file_system_needs_a_driver() {
        let systems = FileSystems::new();
        let mut link = FakeLink::always(claimed());
        assert_eq!(
            mount_volume(&systems, 0x1234, 0x5678, &mut link),
            Err(STATUS_FS_DRIVER_REQUIRED)
        );
        assert!(link.sent.is_empty());
    }

    /// The mount goes to each registered file system in registration order until one claims the
    /// volume: the claim is the first success, the later file systems are not asked, and every
    /// packet carries the same VPB and target.
    #[test]
    fn the_mount_asks_each_file_system_until_one_claims() {
        let mut systems = FileSystems::new();
        systems.register(0xA).unwrap();
        systems.register(0xB).unwrap();
        systems.register(0xC).unwrap();
        let mut link = FakeLink::new(&[declined(), claimed()]);
        assert_eq!(
            mount_volume(&systems, 0x1234, 0x5678, &mut link),
            Ok(0xB),
            "the second file system claimed the volume"
        );
        assert_eq!(link.sent.len(), 2, "the third was not asked");
        assert_eq!(link.sent[0].0, 0xA);
        assert_eq!(link.sent[1].0, 0xB);
        assert_eq!(link.sent[0].1, mount_packet(0x5678, 0x1234));
        assert_eq!(link.sent[1].1, mount_packet(0x5678, 0x1234));
        // The first file system alone claims it: one packet.
        let mut link = FakeLink::always(claimed());
        assert_eq!(mount_volume(&systems, 0x1234, 0x5678, &mut link), Ok(0xA));
        assert_eq!(link.sent.len(), 1);
    }

    /// A packet that cannot be sent at all (the IRP arena ran out, the wait failed) is the
    /// mount's own failure: its status comes back at once, instead of the mount panicking or
    /// falling through to STATUS_FS_DRIVER_REQUIRED, and the later file systems are not asked.
    #[test]
    fn a_send_failure_comes_back_as_the_mounts_status() {
        let mut systems = FileSystems::new();
        systems.register(0xA).unwrap();
        systems.register(0xB).unwrap();
        let mut link = FakeLink::new(&[Err(STATUS_INSUFFICIENT_RESOURCES), claimed()]);
        assert_eq!(
            mount_volume(&systems, 0x1234, 0x5678, &mut link),
            Err(STATUS_INSUFFICIENT_RESOURCES)
        );
        assert_eq!(link.sent.len(), 1, "the second file system was not asked");
        assert_eq!(link.sent[0].0, 0xA);
        // After a decline, a send failure still comes back as itself.
        let mut link = FakeLink::new(&[declined(), Err(STATUS_INSUFFICIENT_RESOURCES)]);
        assert_eq!(
            mount_volume(&systems, 0x1234, 0x5678, &mut link),
            Err(STATUS_INSUFFICIENT_RESOURCES)
        );
        assert_eq!(link.sent.len(), 2);
    }

    /// No file system claims the volume: each is asked in registration order, and the answer is
    /// STATUS_FS_DRIVER_REQUIRED.
    #[test]
    fn no_claim_means_fs_driver_required() {
        let mut systems = FileSystems::new();
        systems.register(0xA).unwrap();
        systems.register(0xB).unwrap();
        systems.register(0xC).unwrap();
        let mut link = FakeLink::always(declined());
        assert_eq!(
            mount_volume(&systems, 0x1234, 0x5678, &mut link),
            Err(STATUS_FS_DRIVER_REQUIRED)
        );
        assert_eq!(
            link.sent
                .iter()
                .map(|(device, _)| *device)
                .collect::<Vec<_>>(),
            [0xA, 0xB, 0xC],
            "each registered file system was asked, in order"
        );
        // After an unregister, the shifted order is the order asked in.
        systems.unregister(0xA).unwrap();
        let mut link = FakeLink::always(declined());
        assert_eq!(
            mount_volume(&systems, 0x1234, 0x5678, &mut link),
            Err(STATUS_FS_DRIVER_REQUIRED)
        );
        assert_eq!(
            link.sent
                .iter()
                .map(|(device, _)| *device)
                .collect::<Vec<_>>(),
            [0xB, 0xC]
        );
    }

    /// The stack attachment: the source linked onto the top of the target's stack — its
    /// AttachedDevice, its StackSize one past the top's, its extension's AttachedTo — and a
    /// source attached already is refused.
    #[test]
    fn attach_links_the_source_onto_the_top_of_the_stack() {
        // SAFETY: the structs are plain integers, all zero a valid device.
        let mut source: DeviceObject = unsafe { core::mem::zeroed() };
        let mut extension: DevObjExtension = unsafe { core::mem::zeroed() };
        assert_eq!(
            link_device(&mut source, &mut extension, 0xD0, 3),
            Some(0xD0)
        );
        assert_eq!(source.attached_device, 0xD0);
        assert_eq!(source.stack_size, 4);
        assert_eq!(extension.attached_to, 0xD0);
        // Attached already: refused, changed nothing.
        assert_eq!(link_device(&mut source, &mut extension, 0xE0, 5), None);
        assert_eq!(source.attached_device, 0xD0);
        assert_eq!(source.stack_size, 4);
        assert_eq!(extension.attached_to, 0xD0);
    }

    /// The hand-over pair round-trips: the boot volume's device out, the mounted volume back.
    #[test]
    fn the_hand_over_pair_round_trips() {
        let mut hand_over = VolumeHandOver::new();
        assert_eq!(hand_over.boot_volume_device(), 0);
        assert_eq!(hand_over.mounted_volume(), 0);
        hand_over.set_boot_volume_device(0xB001);
        hand_over.set_mounted_volume(0x5001);
        assert_eq!(hand_over.boot_volume_device(), 0xB001);
        assert_eq!(hand_over.mounted_volume(), 0x5001);
    }

    /// The boot partition's hand-over slot: the boot sets the device, the address it hands
    /// over reads the same reference back, and a zero address reads none.
    #[test]
    fn the_partition_slot_hands_the_device_over_by_address() {
        let disk: &'static crate::block::memory::MemoryDisk =
            Box::leak(Box::new(crate::block::memory::MemoryDisk::patterned(64)));
        let slot = PartitionSlot::new();
        assert!(unsafe { PartitionSlot::read(0) }.is_none());
        slot.set(disk);
        let address = slot.address();
        assert_ne!(address, 0);
        let read = unsafe { PartitionSlot::read(address) }.expect("the slot holds the device");
        assert!(core::ptr::eq(read, disk));
    }

    /// The codes the flow runs on: STATUS_FS_DRIVER_REQUIRED's documented value, the minor
    /// codes, and the VPB flag.
    #[test]
    fn the_codes_are_the_documented_ones() {
        assert_eq!(STATUS_FS_DRIVER_REQUIRED.0, 0xC000_019C);
        assert_eq!(IRP_MJ_FILE_SYSTEM_CONTROL, 0x0D);
        assert_eq!(IRP_MN_MOUNT_VOLUME, 0x01);
        assert_eq!(IRP_MN_VERIFY_VOLUME, 0x02);
        assert_eq!(IRP_MN_LOAD_FILE_SYSTEM, 0x03);
        assert_eq!(VPB_MOUNTED, 0x0001);
    }
}
